// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Separates tracks into stems on a thread of its own (and the separator's pool, all at
//! the lowest priority). A track takes about a minute, but each piece of it can be played
//! as soon as it is done.
//!
//! Tracks **wanted** on a deck (a stem button pressed, or loaded with stems on) go first,
//! even while a deck plays, on a quarter of the cores. Before each piece, a second or two
//! of work, the deck that will run out of stems soonest is found, and the piece is the
//! next one it will play. Everything else waits until the decks stop, improving stems
//! that can be played already (at the best quality) included.
//!
//! The work is done on a graphics card that has proved itself (see
//! [`stem_device`](crate::stem_device)), else on the CPU.
//!
//! Not RT-safe.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dj_loader::{LoadError, Progress, SeparateError, StemJob};
use dj_separate::{Card, Device, Quality, Separator};

use crate::library_worker::{WorkerEvent, lowest_priority};
use crate::stem_device::{MAX_DIFFERENCE_DB, Verdict, Verdicts, difference_db};
use crate::stem_model::{self, StemModel};

/// How often the queue and the decks are looked at when there is nothing to do.
const POLL: Duration = Duration::from_millis(250);
/// Tracks worked on at once. Each is held decoded (about 85 MB for four minutes).
const MAX_JOBS: usize = match cfg!(any(target_os = "ios", target_os = "android")) {
    // These end apps that use a lot.
    true => 2,
    false => 5,
};
/// How long a track counts as on a deck after it was asked for, before the decks say so.
const GRACE: Duration = Duration::from_secs(5);
/// How long the model stays loaded with nothing to do. It takes a few hundred MB, and
/// loading it again delays the first stems by about a second.
const KEEP_MODEL: Duration = Duration::from_secs(60);
/// A card is tried out when nobody runs out of stems for this long (seconds): a bad
/// driver can take its time.
const TRIAL_LEAD: f64 = 15.0;
/// A card that fails this often is left alone until the app starts again.
const MAX_FAILURES: usize = 3;
/// How much faster than the CPU a card must be.
const MIN_SPEEDUP: f64 = 1.2;

/// Where a deck is.
#[derive(Debug, Clone, PartialEq)]
pub struct Playhead {
    pub path: PathBuf,
    pub seconds: f64,
    pub playing: bool,
}

#[derive(Default)]
struct Queue {
    now: VecDeque<PathBuf>,
    later: VecDeque<PathBuf>,
    playheads: Vec<Playhead>,
}

impl Queue {
    fn push_now(&mut self, path: PathBuf) {
        self.later.retain(|p| *p != path);
        if !self.now.contains(&path) {
            self.now.push_back(path);
        }
    }

    fn push_later(&mut self, path: PathBuf) {
        if !self.now.contains(&path) && !self.later.contains(&path) {
            self.later.push_back(path);
        }
    }
}

struct Shared {
    queue: Mutex<Queue>,
    woken: Condvar,
    events: mpsc::Sender<WorkerEvent>,
    stop: Arc<AtomicBool>,
    /// A deck plays.
    paused: Arc<AtomicBool>,
    downloading: AtomicBool,
    low_memory: AtomicBool,
    engine_rate: u32,
    /// Graphics cards may be used.
    gpu: AtomicBool,
    quality: Mutex<Quality>,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, event: WorkerEvent) {
        let _ = self.events.send(event);
    }

    fn quality(&self) -> Quality {
        *self.quality.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
}

pub struct StemsWorker {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl StemsWorker {
    pub fn spawn(
        events: mpsc::Sender<WorkerEvent>,
        stop: Arc<AtomicBool>,
        paused: Arc<AtomicBool>,
        engine_rate: u32,
        gpu: bool,
        quality: Quality,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            woken: Condvar::new(),
            events,
            stop,
            paused,
            downloading: AtomicBool::new(false),
            low_memory: AtomicBool::new(false),
            engine_rate,
            gpu: AtomicBool::new(gpu),
            quality: Mutex::new(quality),
        });
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("stems".into())
            .spawn(move || {
                lowest_priority();
                Worker::new(&thread_shared).run();
            })?;
        Ok(Self {
            shared,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// Separate `path` once the decks stop.
    pub fn queue(&self, path: PathBuf) {
        self.shared.queue().push_later(dj_platform::canonical(path));
        self.shared.woken.notify_all();
    }

    /// Separate `path` for a deck, whatever the decks do.
    pub fn queue_now(&self, path: PathBuf) {
        self.shared.queue().push_now(dj_platform::canonical(path));
        self.shared.woken.notify_all();
    }

    pub fn set_playheads(&self, playheads: Vec<Playhead>) {
        self.shared.queue().playheads = playheads;
    }

    /// Whether graphics cards may be used, from now on.
    pub fn set_gpu(&self, on: bool) {
        self.shared.gpu.store(on, Ordering::Relaxed);
    }

    /// How much work to put into tracks begun from now on.
    pub fn set_quality(&self, quality: Quality) {
        let mut own = self.shared.quality.lock();
        match &mut own {
            Ok(own) => **own = quality,
            Err(poisoned) => **poisoned.get_mut() = quality,
        }
    }

    /// Put off all but one track, and let go of the model if there's none.
    pub fn free_memory(&self) {
        self.shared.low_memory.store(true, Ordering::Relaxed);
        self.shared.woken.notify_all();
    }

    /// Forget the tracks that wait for the decks to stop.
    pub fn clear(&self) {
        self.shared.queue().later.clear();
    }

    /// Download the model, unless that is already going on.
    pub fn download_model(&self) {
        if self.shared.downloading.swap(true, Ordering::Relaxed) {
            return;
        }
        let shared = Arc::clone(&self.shared);
        // Not joined: a connection that hangs mustn't hold up quitting. The file only
        // appears once it is whole.
        let spawned = std::thread::Builder::new()
            .name("stem model".into())
            .spawn(move || {
                shared.send(WorkerEvent::StemModel(StemModel::Downloading(0)));
                let result = stem_model::download(&stem_model::path(), &mut |percent| {
                    shared.send(WorkerEvent::StemModel(StemModel::Downloading(percent)));
                    !shared.stopping()
                });
                shared.downloading.store(false, Ordering::Relaxed);
                shared.send(WorkerEvent::StemModel(StemModel::current()));
                if let Err(err) = result {
                    tracing::warn!("stem model: {err}");
                    shared.send(WorkerEvent::Problem(format!(
                        "Couldn't download the stem model: {err}"
                    )));
                }
                shared.woken.notify_all();
            });
        if let Err(err) = spawned {
            tracing::error!("cannot start the download thread: {err}");
            self.shared.downloading.store(false, Ordering::Relaxed);
        }
    }

    /// Wait for the thread to end, once told to stop.
    pub fn join(&self) {
        self.shared.woken.notify_all();
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// A track being worked on.
struct Active {
    job: StemJob,
    /// Asked for by a deck, and when.
    wanted: Option<Instant>,
    /// The stems file is there, though it may still be improved.
    told: bool,
    /// How long after that it had something to play.
    first_after: Option<Duration>,
}

impl Active {
    /// Where on the track someone waits for stems, `ahead` seconds from now: the deck
    /// that will run out soonest, and in how long. `None`: nobody does.
    fn focus(&self, playheads: &[Playhead], ahead: f64) -> Option<(f64, f64)> {
        let asked = self.wanted?;
        // Improving it can wait.
        if self.job.is_playable() {
            return None;
        }
        let decks = playheads
            .iter()
            .filter(|p| p.path == self.job.path())
            .map(|p| {
                let seconds = match p.playing {
                    true => p.seconds + ahead,
                    false => p.seconds,
                };
                (seconds, self.job.lead(seconds))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        // Only just asked for: the decks may not have said yet.
        decks.or((asked.elapsed() < GRACE).then(|| (0.0, self.job.lead(0.0))))
    }
}

/// The model, ready on some device.
struct Loaded {
    separator: Separator,
    /// `None`: the CPU.
    card: Option<Card>,
    /// A card nothing is known of yet, to be tried out.
    untried: Option<Card>,
}

struct Worker<'a> {
    shared: &'a Shared,
    separator: Option<Loaded>,
    /// Cards that failed while in use, and how often.
    failures: usize,
    active: Vec<Active>,
    /// How long the last piece took.
    last_step: Duration,
    idle_since: Instant,
    said: Option<String>,
}

impl<'a> Worker<'a> {
    fn new(shared: &'a Shared) -> Self {
        Self {
            shared,
            separator: None,
            failures: 0,
            active: Vec::new(),
            last_step: Duration::from_millis(1500),
            idle_since: Instant::now(),
            said: None,
        }
    }

    fn run(mut self) {
        while !self.shared.stopping() {
            if self.shared.low_memory.swap(false, Ordering::Relaxed) {
                while self.active.len() > 1 {
                    self.put_one_off();
                }
                if self.active.is_empty() {
                    self.separator = None;
                }
            }
            // Tracks wait for the model; the settings and the stem buttons say so.
            if stem_model::path().is_file() && self.work() {
                self.idle_since = Instant::now();
                continue;
            }
            let queue = self.shared.queue();
            if self.idle_since.elapsed() > KEEP_MODEL {
                self.separator = None;
            }
            if queue.now.is_empty() {
                let _ = self
                    .shared
                    .woken
                    .wait_timeout(queue, POLL)
                    .unwrap_or_else(PoisonError::into_inner);
            } else {
                // No model yet: don't spin on what waits for it.
                drop(queue);
                std::thread::sleep(POLL);
            }
        }
    }

    /// Do one piece of work. Returns whether there was any.
    fn work(&mut self) -> bool {
        // Kept until the piece is done. Not in the background, where it has to wait.
        let gpu = match self.use_gpu() {
            true => dj_platform::gpu_work(),
            false => None,
        };
        if self.use_gpu() && gpu.is_none() {
            return false;
        }
        let asked = self.shared.queue().now.pop_front();
        if let Some(path) = asked {
            self.begin(path, true);
            return true;
        }
        let playheads = self.shared.queue().playheads.clone();
        let ahead = self.last_step.as_secs_f64();
        if self.try_card(&playheads) {
            return true;
        }
        let soonest = self
            .active
            .iter()
            .enumerate()
            .filter_map(|(i, a)| Some((i, a.focus(&playheads, ahead)?)))
            .min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1));
        if let Some((i, (focus, _))) = soonest {
            self.step(i, focus, true);
            return true;
        }
        // Nobody waits for the rest.
        if self.shared.paused() {
            if !self.active.is_empty() {
                let what = match self.active.iter().all(|a| a.told) {
                    true => "Improving",
                    false => "Separating",
                };
                self.say(format!("{what} stems: paused while a deck plays"));
            }
            return false;
        }
        if self.active.is_empty() {
            let Some(path) = self.shared.queue().later.pop_front() else {
                return false;
            };
            self.begin(path, false);
        } else {
            self.step(0, 0.0, false);
        }
        true
    }

    fn use_gpu(&self) -> bool {
        self.shared.gpu.load(Ordering::Relaxed) && self.failures < MAX_FAILURES
    }

    /// If there is a card to try out, and time to, see whether it gives the CPU's result,
    /// and use it from now on if so. Returns whether one was tried.
    fn try_card(&mut self, playheads: &[Playhead]) -> bool {
        let time = self
            .active
            .iter()
            .filter_map(|a| a.focus(playheads, 0.0))
            .all(|(_, lead)| lead > TRIAL_LEAD);
        if !time || !self.use_gpu() {
            return false;
        }
        let Some(card) = self.separator.as_mut().and_then(|l| l.untried.take()) else {
            return false;
        };
        let Some(active) = self.active.iter().find(|a| a.job.progress() > 0.0) else {
            // Nothing to compare with yet.
            if let Some(loaded) = &mut self.separator {
                loaded.untried = Some(card);
            }
            return false;
        };
        let verdicts = Verdicts::new();
        // Without a note that it's being tried, a driver that takes the app down would do
        // so every time.
        if !verdicts.set(&card, Verdict::Trying, "") {
            return false;
        }
        let shared = self.shared;
        let quiet = shared.paused();
        let outcome = load_on(Device::Gpu(card.clone()), active.job.quality())
            .map_err(SeparateError::from)
            .and_then(|separator| {
                let compared = active
                    .job
                    .compare(&separator, quiet, || !shared.stopping())?;
                Ok((separator, compared))
            });
        let (verdict, note, separator) = match outcome {
            // Quitting says nothing about the card.
            Err(SeparateError::Stopped) | Ok((_, None)) => {
                verdicts.forget(&card);
                return true;
            }
            Err(err) => (Verdict::Bad, err.to_string(), None),
            Ok((separator, Some(c))) => {
                let difference = difference_db(&c.second, c.first);
                let speedup = c.first_took.as_secs_f64() / c.second_took.as_secs_f64().max(1e-6);
                let note = format!(
                    "{difference:.0} dB from the CPU, {speedup:.1} times as fast ({:.2?}, {:.2?})",
                    c.second_took, c.first_took
                );
                match difference < MAX_DIFFERENCE_DB && speedup > MIN_SPEEDUP {
                    true => (Verdict::Good, note, Some(separator)),
                    false => (Verdict::Bad, note, None),
                }
            }
        };
        tracing::info!("trying {} for stems: {verdict:?}, {note}", card.name);
        verdicts.set(&card, verdict, &note);
        match separator {
            Some(separator) => {
                self.take_model(Ok(Loaded {
                    separator,
                    card: Some(card),
                    untried: None,
                }));
            }
            // There may be another.
            None => {
                if let Some(loaded) = &mut self.separator {
                    loaded.untried = untried(&verdicts);
                }
            }
        }
        true
    }

    fn begin(&mut self, path: PathBuf, wanted: bool) {
        let wanted = wanted.then(Instant::now);
        if let Some(active) = self.active.iter_mut().find(|a| a.job.path() == path) {
            active.wanted = wanted.or(active.wanted);
            return;
        }
        let quality = self.shared.quality();
        let file = dj_loader::stems_path(&path);
        let enough = match wanted {
            // What there is loads with the track.
            Some(_) => file.is_file(),
            None => dj_loader::stems_quality(&file) >= Some(quality),
        };
        if enough {
            return;
        }
        if self.active.len() >= MAX_JOBS {
            self.put_one_off();
        }
        self.say(format!("Separating stems: {}", file_name(&path)));
        let shared = self.shared;
        let suits = |l: &Loaded| l.separator.suits(quality);
        let model_missing = !self.separator.as_ref().is_some_and(suits);
        let use_gpu = self.use_gpu();
        // Both take a moment, and someone may be waiting.
        let (model, job) = std::thread::scope(|scope| {
            let model = model_missing.then(|| {
                scope.spawn(|| {
                    lowest_priority();
                    load_model(use_gpu, quality)
                })
            });
            let job = StemJob::start(&path, shared.engine_rate, quality, &mut || {
                !shared.stopping()
            });
            (model.map(|m| m.join()), job)
        });
        match model {
            None => {}
            Some(Ok(result)) => {
                if !self.take_model(result) {
                    return;
                }
            }
            Some(Err(_)) => {
                tracing::error!("loading the stem model panicked");
                return;
            }
        }
        match job {
            Ok(job) => {
                if let Some(data) = job.data() {
                    shared.send(WorkerEvent::StemsStarted(path, data));
                }
                self.active.push(Active {
                    job,
                    wanted,
                    told: false,
                    first_after: None,
                });
            }
            Err(err) => self.failed(&path, &err),
        }
    }

    /// Keep the loaded model. If it's no good, give up on everything.
    fn take_model(&mut self, result: Result<Loaded, dj_separate::Error>) -> bool {
        match result {
            Ok(loaded) => {
                let device = match &loaded.card {
                    Some(card) => card.name.clone(),
                    None => "the processor".to_string(),
                };
                tracing::info!("separating stems on {device}");
                self.shared.send(WorkerEvent::StemDevice(device));
                self.separator = Some(loaded);
                true
            }
            Err(err) => {
                tracing::warn!("stem model: {err}");
                for active in self.active.drain(..) {
                    let path = active.job.path().to_path_buf();
                    self.shared.send(WorkerEvent::StemsStopped(path));
                }
                let mut queue = self.shared.queue();
                queue.now.clear();
                queue.later.clear();
                drop(queue);
                self.say(String::new());
                self.shared
                    .send(WorkerEvent::Problem(format!("No stems: {err}")));
                false
            }
        }
    }

    /// Make room: put off the job nobody waits for, or else the oldest. Its stems so far
    /// stay on the decks that have them.
    fn put_one_off(&mut self) {
        let playheads = self.shared.queue().playheads.clone();
        let i = self
            .active
            .iter()
            .position(|a| a.focus(&playheads, 0.0).is_none())
            .unwrap_or(0);
        let path = self.active.remove(i).job.path().to_path_buf();
        self.shared.send(WorkerEvent::StemsStopped(path.clone()));
        self.shared.queue().push_later(path);
    }

    /// Separate one piece of a job. `wanted`: for a deck, so don't wait for the decks.
    fn step(&mut self, i: usize, focus: f64, wanted: bool) {
        let shared = self.shared;
        // Put away while the jobs waited for the decks, or not to be used any more.
        let quality = self.active[i].job.quality();
        let use_gpu = self.use_gpu();
        if self
            .separator
            .as_ref()
            .is_some_and(|l| !l.separator.suits(quality) || (l.card.is_some() && !use_gpu))
        {
            self.separator = None;
        }
        if self.separator.is_none() && !self.take_model(load_model(use_gpu, quality)) {
            return;
        }
        let Some(Loaded { separator, .. }) = &self.separator else {
            return;
        };
        let active = &mut self.active[i];
        let started = Instant::now();
        let quiet = shared.paused();
        let go_on = || {
            let give_way = !wanted && (shared.paused() || !shared.queue().now.is_empty());
            !shared.stopping() && !give_way
        };
        let result = active.job.step(separator, focus, quiet, go_on);
        let path = active.job.path().to_path_buf();
        let told = active.told;
        let percent = (active.job.progress() * 100.0) as u32;
        match result {
            Ok(Progress::Playable) => {
                active.told = true;
                tracing::info!("stems for {}: playable", path.display());
                shared.send(WorkerEvent::StemsReady(path));
            }
            Ok(Progress::Done) => {
                let done = self.active.remove(i);
                let asked = done.wanted.map(|asked| asked.elapsed());
                tracing::info!("stems for {}: done, {asked:.1?} after", path.display());
                self.say(String::new());
                if !done.told {
                    shared.send(WorkerEvent::StemsReady(path));
                }
            }
            Ok(Progress::Going) => {
                if let (None, Some(asked)) = (active.first_after, active.wanted) {
                    active.first_after = Some(asked.elapsed());
                    tracing::info!(
                        "stems for {}: first piece, at {focus:.1} s, after {:.1?}",
                        path.display(),
                        asked.elapsed()
                    );
                }
                self.last_step = started.elapsed();
                let waiting = self.active.len() - 1 + {
                    let queue = shared.queue();
                    queue.now.len() + queue.later.len()
                };
                let waiting = match waiting {
                    0 => String::new(),
                    n => format!(", {n} more waiting"),
                };
                let name = file_name(&path);
                let what = match told {
                    true => "Improving",
                    false => "Separating",
                };
                self.say(format!("{what} stems: {name} {percent}%{waiting}"));
            }
            // Gave way; the piece is done again later.
            Err(SeparateError::Stopped) => {}
            // So is this one, on the CPU: cards go away when a laptop sleeps, say.
            Err(SeparateError::Separate(dj_separate::Error::Gpu(err))) => {
                tracing::warn!("separating on the graphics card: {err}");
                self.failures += 1;
                self.separator = None;
                self.take_model(load_model(false, quality));
            }
            Err(err) => {
                self.active.remove(i);
                self.failed(&path, &err);
            }
        }
    }

    fn failed(&mut self, path: &Path, err: &SeparateError) {
        self.say(String::new());
        self.shared
            .send(WorkerEvent::StemsStopped(path.to_path_buf()));
        if matches!(err, SeparateError::Load(LoadError::Cancelled)) {
            return;
        }
        tracing::warn!("stems for {}: {err}", path.display());
        self.shared.send(WorkerEvent::Problem(format!(
            "Couldn't separate stems for {}: {err}",
            file_name(path)
        )));
    }

    fn say(&mut self, status: String) {
        if self.said.as_ref() != Some(&status) {
            self.shared.send(WorkerEvent::Status(status.clone()));
            self.said = Some(status);
        }
    }
}

/// The model on the best card known to be good, else on the CPU.
fn load_model(gpu: bool, quality: Quality) -> Result<Loaded, dj_separate::Error> {
    let mut to_try = None;
    if gpu {
        let verdicts = Verdicts::new();
        for card in dj_separate::cards() {
            match verdicts.get(&card) {
                Some(Verdict::Good) => {}
                Some(Verdict::Bad | Verdict::Trying) => continue,
                None => {
                    to_try = Some(card);
                    break;
                }
            }
            match load_on(Device::Gpu(card.clone()), quality) {
                Ok(separator) => {
                    return Ok(Loaded {
                        separator,
                        card: Some(card),
                        untried: None,
                    });
                }
                Err(err) => tracing::warn!("{}: {err}", card.name),
            }
        }
    }
    Ok(Loaded {
        separator: load_on(Device::Cpu, quality)?,
        card: None,
        untried: to_try,
    })
}

/// The first card nothing is known of.
fn untried(verdicts: &Verdicts) -> Option<Card> {
    let cards = dj_separate::cards();
    cards.into_iter().find(|card| verdicts.get(card).is_none())
}

fn load_on(device: Device, quality: Quality) -> Result<Separator, dj_separate::Error> {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let path = stem_model::path();
    Separator::new(&path, &device, quality, cores, cores / 4, lowest_priority)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_wanted_now_leave_the_queue_for_later() {
        let mut queue = Queue::default();
        for path in ["a", "b", "a"] {
            queue.push_later(path.into());
        }
        queue.push_now("b".into());
        queue.push_now("b".into());
        queue.push_later("b".into());
        assert_eq!(queue.now, [PathBuf::from("b")]);
        assert_eq!(queue.later, [PathBuf::from("a")]);
    }

    #[test]
    fn the_deck_that_runs_out_first_is_served_first() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/tone-44k1-stereo.flac");
        let job = StemJob::start(&path, 48_000, Quality::Standard, &mut || true).unwrap();
        let path = job.path().to_path_buf();
        let mut active = Active {
            job,
            wanted: None,
            told: false,
            first_after: None,
        };
        let playhead = |seconds, playing| Playhead {
            path: path.clone(),
            seconds,
            playing,
        };
        let decks = [playhead(1.0, true)];
        assert_eq!(active.focus(&decks, 1.5), None, "only being prepared");
        active.wanted = Some(Instant::now());
        // Where it will be when the piece is done; a stopped deck stays put.
        assert_eq!(active.focus(&decks, 1.5), Some((2.5, 0.0)));
        assert_eq!(active.focus(&[playhead(1.0, false)], 1.5), Some((1.0, 0.0)));
        // Just asked for, not on a deck yet; then taken off it.
        assert_eq!(active.focus(&[], 1.5), Some((0.0, 0.0)));
        active.wanted = Instant::now().checked_sub(GRACE * 2);
        assert_eq!(active.focus(&[], 1.5), None);
    }
}
