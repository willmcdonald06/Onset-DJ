// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Background library maintenance, on its own thread with its own database connection:
//!
//! - **Scanning:** the music folders and any USB drives, for new, changed and removed
//!   tracks (only new or changed files are opened, to read their tags). Folders are
//!   rescanned every [`RESCAN_INTERVAL`] or on request; drives are looked for every
//!   [`DRIVE_POLL_INTERVAL`], and scanned when one appears.
//! - **Sidecars:** analysis files from the offline analyzer are imported as they appear
//!   or change.
//! - **Analysis:** tracks picked in the browser ([`LibraryWorker::analyse`]) are
//!   decoded and analysed one at a time; with automatic analysis on, so is every track
//!   with no analysis yet. Which analyses run (beatgrid, key, stems) is up to the
//!   [`AnalysisSettings`].
//! - **Stems:** separated by the offline analyzer (`tools/analyze/analyze.py
//!   --stems-only`), a Python program run as a child process on a thread of its own:
//!   it takes minutes a track. It is paused (SIGSTOP) while a deck plays.
//!
//! Not RT-safe. Uses one core while analysing, at the lowest CPU priority. While a
//! deck plays ([`LibraryWorker::set_paused`]) analysis and the timed rescans wait:
//! decoding whole tracks allocates and frees hundreds of megabytes a minute, and on a
//! machine short of memory that stalls the audio thread long enough to drop out. A
//! RESCAN pressed by hand, or a drive plugged in, still scans at once.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dj_analysis::{ANALYSIS_VERSION, TrackAnalysis as Analysis};
use dj_engine::BeatGrid;
use dj_library::{AnalysisSource, Library, Sidecar, TrackAnalysis, TrackTags, sidecar_path};

use crate::settings::AnalysisSettings;

const RESCAN_INTERVAL: Duration = Duration::from_secs(120);
const DRIVE_POLL_INTERVAL: Duration = Duration::from_secs(3);
/// Grids the in-app analysis is less sure of than this are not used for sync. The
/// confidence is the share of the track's onset weight on the grid's beats; measured
/// against a neural beat tracker, every right grid scored at least 0.18, and most
/// tracks below it have no steady tempo (live drummers, tempo changes).
pub const MIN_GRID_CONFIDENCE: f64 = 0.18;
/// Sample rate for background analysis (results are stored in seconds).
const ANALYSIS_RATE: u32 = 48_000;

/// A place tracks come from, for the browser's source list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub path: PathBuf,
    pub removable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerEvent {
    /// Tracks were added, changed or analysed: reload the browser's list.
    Changed,
    /// The folders and drives available, when they change.
    Sources(Vec<Source>),
    /// What the worker is doing, for the status line ("" when idle).
    Status(String),
    /// Something went wrong that the user should hear about once (no analyzer for
    /// stems, a failed separation).
    Problem(String),
    /// An import finished: what it did.
    Imported(String),
    /// A track's stems file was written.
    StemsReady(PathBuf),
}

enum Request {
    Rescan,
    /// Analyse these tracks next. `force` redoes ones already analysed.
    Analyse {
        paths: Vec<PathBuf>,
        force: bool,
    },
    Settings(AnalysisSettings),
    /// Scan these folders from now on.
    Folders(Vec<PathBuf>),
    ImportSerato,
}

pub struct LibraryWorker {
    requests: mpsc::Sender<Request>,
    events: mpsc::Receiver<WorkerEvent>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LibraryWorker {
    pub fn spawn(
        database: PathBuf,
        folders: Vec<PathBuf>,
        settings: AnalysisSettings,
    ) -> std::io::Result<Self> {
        let folders = canonical(folders);
        let (requests, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let paused = Arc::new(AtomicBool::new(false));
        let thread_paused = Arc::clone(&paused);
        let log = database.with_file_name("analyzer.log");
        let stems =
            StemsWorker::spawn(outbox.clone(), Arc::clone(&stop), Arc::clone(&paused), log)?;
        let thread = std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                lowest_priority();
                let library = match Library::open(&database) {
                    Ok(library) => library,
                    Err(err) => {
                        tracing::error!("library worker: {err}");
                        return;
                    }
                };
                Worker {
                    library,
                    folders,
                    drives: Vec::new(),
                    inbox,
                    outbox,
                    stop: thread_stop,
                    paused: thread_paused,
                    settings,
                    queue: VecDeque::new(),
                    queued_total: 0,
                    stems,
                    stems_swept: false,
                    database,
                }
                .run();
            })?;
        Ok(Self {
            requests,
            events,
            stop,
            paused,
            thread: Some(thread),
        })
    }

    /// Hold off background analysis and timed rescans (while a deck plays).
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn rescan(&self) {
        let _ = self.requests.send(Request::Rescan);
    }

    /// Analyse `paths` ahead of anything else. Tracks already analysed are skipped
    /// unless `force`.
    pub fn analyse(&self, paths: Vec<PathBuf>, force: bool) {
        let _ = self.requests.send(Request::Analyse { paths, force });
    }

    /// Bring in Serato's cues, loops and crates.
    pub fn import_serato(&self) {
        let _ = self.requests.send(Request::ImportSerato);
    }

    /// Scan these folders from now on. Tracks in folders left out leave the library's
    /// lists (their cues stay saved, in case they come back).
    pub fn set_folders(&self, folders: Vec<PathBuf>) {
        let _ = self.requests.send(Request::Folders(folders));
    }

    /// Use these analysis settings from now on.
    pub fn set_settings(&self, settings: AnalysisSettings) {
        let _ = self.requests.send(Request::Settings(settings));
    }

    pub fn try_event(&self) -> Option<WorkerEvent> {
        self.events.try_recv().ok()
    }
}

impl Drop for LibraryWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::Rescan);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    library: Library,
    folders: Vec<PathBuf>,
    drives: Vec<Source>,
    inbox: mpsc::Receiver<Request>,
    outbox: mpsc::Sender<WorkerEvent>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    settings: AnalysisSettings,
    /// Tracks picked for analysis, in order, and whether to redo them.
    queue: VecDeque<(PathBuf, bool)>,
    /// How many were queued since the queue was last empty (for "3 of 10").
    queued_total: usize,
    stems: StemsWorker,
    /// Whether every track missing stems has been handed to the stems worker (with
    /// automatic analysis and stems on).
    stems_swept: bool,
    /// Where the library is, to back it up beside it.
    database: PathBuf,
}

fn canonical(folders: Vec<PathBuf>) -> Vec<PathBuf> {
    folders.into_iter().map(dj_platform::canonical).collect()
}

/// Run this thread at the lowest CPU priority, so it always gives way.
fn lowest_priority() {
    if !dj_platform::lower_thread_priority(dj_platform::Priority::Lowest) {
        tracing::debug!("couldn't lower the library thread's priority");
    }
}

impl Worker {
    fn run(mut self) {
        self.send(WorkerEvent::Sources(self.sources()));
        let mut next_scan = Instant::now();
        let mut next_drive_poll = Instant::now();
        // A scan asked for (RESCAN, a new drive): done even while paused.
        let mut scan_now = true;
        let mut said_paused = false;
        while !self.stopping() {
            let now = Instant::now();
            let paused = self.paused.load(Ordering::Relaxed);
            if now >= next_drive_poll {
                next_drive_poll = now + DRIVE_POLL_INTERVAL;
                let drives = removable_drives();
                if drives != self.drives {
                    self.drives = drives;
                    self.send(WorkerEvent::Sources(self.sources()));
                    scan_now = true;
                }
            }
            if scan_now || (now >= next_scan && !paused) {
                scan_now = false;
                self.scan_all();
                next_scan = Instant::now() + RESCAN_INTERVAL;
            }
            let analysed = match paused {
                true => {
                    if !said_paused && self.has_work() {
                        let waiting = match self.queue.len() {
                            0 => String::new(),
                            n => format!(" ({n} waiting)"),
                        };
                        self.send(WorkerEvent::Status(format!(
                            "Analysis paused while a deck plays{waiting}"
                        )));
                        said_paused = true;
                    }
                    false
                }
                false => {
                    if std::mem::take(&mut said_paused) {
                        self.send(WorkerEvent::Status(String::new()));
                    }
                    self.analyse_next()
                }
            };
            // With work left, keep going; when idle, wait for a request or a timer.
            let wait = match analysed {
                true => Duration::ZERO,
                false => DRIVE_POLL_INTERVAL,
            };
            match self.inbox.recv_timeout(wait) {
                Ok(Request::Rescan) => scan_now = true,
                Ok(Request::Analyse { paths, force }) => {
                    if self.queue.is_empty() {
                        self.queued_total = 0;
                    }
                    for path in paths {
                        if !self.queue.iter().any(|(p, _)| *p == path) {
                            self.queue.push_back((path, force));
                            self.queued_total += 1;
                        }
                    }
                    // Say so at once if the decks hold it up.
                    said_paused = false;
                }
                Ok(Request::Settings(settings)) => {
                    if settings.stems != self.settings.stems || settings.auto != self.settings.auto
                    {
                        self.stems_swept = false;
                    }
                    self.stems.set_analyzer(settings.analyzer.clone());
                    self.settings = settings;
                }
                Ok(Request::ImportSerato) => self.import_serato(),
                Ok(Request::Folders(folders)) => {
                    let folders = canonical(folders);
                    for gone in self.folders.iter().filter(|f| !folders.contains(f)) {
                        if let Err(err) = self.library.mark_missing(gone, &[]) {
                            tracing::warn!("removing {}: {err}", gone.display());
                        }
                    }
                    self.folders = folders;
                    self.send(WorkerEvent::Sources(self.sources()));
                    self.send(WorkerEvent::Changed);
                    // Also brings back tracks that are in a folder still scanned.
                    scan_now = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn import_serato(&mut self) {
        // Pick up files added since the last scan.
        self.scan_all();
        let now = unix_now();
        let backup = self
            .database
            .with_file_name(format!("library before import {now}.db"));
        if let Err(err) = self.library.back_up(&backup) {
            self.send(WorkerEvent::Problem(format!(
                "Nothing imported: couldn't back up the library first ({err})"
            )));
            return;
        }
        let folders: Vec<PathBuf> = self.sources().into_iter().map(|s| s.path).collect();
        let (stop, outbox) = (Arc::clone(&self.stop), self.outbox.clone());
        let result = crate::import::serato(&mut self.library, &folders, now, |done, total| {
            if done % 50 == 0 {
                let status = format!("Importing from Serato: {done} of {total}");
                let _ = outbox.send(WorkerEvent::Status(status));
            }
            !stop.load(Ordering::Relaxed)
        });
        self.send(WorkerEvent::Status(String::new()));
        self.send(WorkerEvent::Changed);
        match result {
            Ok(summary) => {
                tracing::info!("{summary} (library backed up to {})", backup.display());
                self.send(WorkerEvent::Imported(summary.to_string()));
            }
            Err(err) => self.send(WorkerEvent::Problem(format!(
                "The import stopped part way: {err}. The library from before is {}",
                backup.display()
            ))),
        }
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn send(&self, event: WorkerEvent) {
        let _ = self.outbox.send(event);
    }

    fn sources(&self) -> Vec<Source> {
        let folders = self.folders.iter().map(|path| Source {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            path: path.clone(),
            removable: false,
        });
        folders.chain(self.drives.iter().cloned()).collect()
    }

    fn scan_all(&mut self) {
        let roots: Vec<PathBuf> = self.sources().into_iter().map(|s| s.path).collect();
        for root in roots {
            if self.stopping() {
                return;
            }
            self.send(WorkerEvent::Status(format!("Scanning {}…", root.display())));
            match self.scan(&root) {
                Ok(()) => self.send(WorkerEvent::Changed),
                Err(err) => tracing::warn!("scanning {}: {err}", root.display()),
            }
        }
        self.send(WorkerEvent::Status(String::new()));
    }

    /// Scan one folder tree: add or update changed files, import new sidecars, and
    /// mark tracks that have gone as missing.
    fn scan(&mut self, root: &Path) -> Result<(), dj_library::LibraryError> {
        // Canonical paths throughout, matching how loaded tracks are looked up.
        let root = dj_platform::canonical(root);
        let root = root.as_path();
        let mut files = Vec::new();
        collect_audio(root, &mut files);
        let now = unix_now();
        for (i, file) in files.iter().enumerate() {
            if self.stopping() {
                return Ok(());
            }
            let Ok(meta) = std::fs::metadata(file) else {
                continue;
            };
            let (size, mtime) = (meta.len(), mtime_of(&meta));
            if self.library.needs_scan(file, size, mtime)? {
                let tags = match dj_loader::read_tags(file) {
                    Ok(tags) => TrackTags {
                        title: tags.title,
                        artist: tags.artist,
                        album: tags.album,
                        duration: tags.duration,
                    },
                    Err(err) => {
                        tracing::debug!("{}: {err}", file.display());
                        continue;
                    }
                };
                self.library.upsert_scanned(file, size, mtime, &tags, now)?;
            }
            self.import_sidecar(file)?;
            if i % 200 == 199 {
                self.send(WorkerEvent::Changed);
            }
        }
        self.library.mark_missing(root, &files)?;
        Ok(())
    }

    /// Import `file`'s sidecar if it is new or has changed since the last import.
    fn import_sidecar(&mut self, file: &Path) -> Result<(), dj_library::LibraryError> {
        let path = sidecar_path(file);
        let Ok(meta) = std::fs::metadata(&path) else {
            return Ok(());
        };
        let mtime = mtime_of(&meta);
        if self.library.sidecar_mtime(file)? == Some(mtime) {
            return Ok(());
        }
        match Sidecar::read(&path) {
            Ok(sidecar) => {
                let analysis = TrackAnalysis {
                    bpm: sidecar.bpm,
                    grid_anchor: sidecar.first_downbeat,
                    key: sidecar.key(),
                };
                self.library.set_analysis(
                    file,
                    &analysis,
                    AnalysisSource::Sidecar,
                    sidecar.version,
                    Some(mtime),
                )?;
            }
            Err(err) => tracing::warn!("{err}"),
        }
        Ok(())
    }

    /// Whether there is analysis waiting to be done.
    fn has_work(&self) -> bool {
        !self.queue.is_empty()
            || (self.settings.auto
                && self
                    .library
                    .needing_analysis(ANALYSIS_VERSION, 1)
                    .is_ok_and(|next| !next.is_empty()))
    }

    /// Analyse one track: the next one picked, else (with automatic analysis on) one
    /// that has none. Returns whether there was one.
    fn analyse_next(&mut self) -> bool {
        if let Some((path, force)) = self.queue.pop_front() {
            let done = self.queued_total - self.queue.len();
            let progress = match self.queued_total {
                1 => String::new(),
                total => format!(" ({done} of {total})"),
            };
            if force || self.needs_analysis(&path) {
                self.analyse(&path, &progress);
            }
            self.queue_stems(&path);
            if self.queue.is_empty() {
                self.send(WorkerEvent::Status(String::new()));
            }
            return true;
        }
        if !self.settings.auto {
            return false;
        }
        let next = match self.library.needing_analysis(ANALYSIS_VERSION, 1) {
            Ok(next) => next,
            Err(err) => {
                tracing::warn!("{err}");
                return false;
            }
        };
        let Some(path) = next.into_iter().next() else {
            self.sweep_stems();
            return false;
        };
        self.analyse(&path, "");
        self.queue_stems(&path);
        self.send(WorkerEvent::Status(String::new()));
        true
    }

    /// Whether `path` has no up-to-date analysis of the parts asked for.
    fn needs_analysis(&self, path: &Path) -> bool {
        let Ok(Some(track)) = self.library.track(path) else {
            return true;
        };
        let current = match track.analysis_source {
            Some(AnalysisSource::Sidecar) => true,
            Some(AnalysisSource::App) => track.analysis_version >= Some(ANALYSIS_VERSION),
            None => false,
        };
        !current
            || (self.settings.grid && track.analysis.bpm.is_none())
            || (self.settings.key && track.analysis.key.is_none())
    }

    /// Run the in-app analyses asked for on `path` and store what they find.
    fn analyse(&mut self, path: &Path, progress: &str) {
        let parts = self.settings.parts();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.send(WorkerEvent::Status(format!("Analysing {name}{progress}…")));
        let analysis = match dj_loader::analyze_file(path, ANALYSIS_RATE, parts) {
            Ok(analysis) => to_library(&analysis),
            Err(err) => {
                tracing::debug!("analysing {}: {err}", path.display());
                // Store an empty analysis so a broken file isn't retried forever.
                TrackAnalysis::default()
            }
        };
        if let Err(err) =
            self.library
                .set_app_analysis(path, &analysis, parts.grid, parts.key, ANALYSIS_VERSION)
        {
            tracing::warn!("{err}");
        }
        self.send(WorkerEvent::Changed);
    }

    /// Hand `path` to the stems worker if stems are wanted and it has none.
    fn queue_stems(&self, path: &Path) {
        if self.settings.stems && !dj_loader::stems_path(path).is_file() {
            self.stems.queue(path.to_path_buf());
        }
    }

    /// With automatic analysis and stems on: hand over every track missing stems,
    /// once (until the settings change or the library is rescanned).
    fn sweep_stems(&mut self) {
        if self.stems_swept || !(self.settings.auto && self.settings.stems) {
            return;
        }
        self.stems_swept = true;
        let Ok(tracks) = self.library.tracks() else {
            return;
        };
        for track in tracks {
            self.queue_stems(&track.path);
        }
    }
}

/// Separates stems with the offline analyzer, one track at a time, on its own thread.
struct StemsWorker {
    jobs: mpsc::Sender<StemsJob>,
}

enum StemsJob {
    Separate(PathBuf),
    Analyzer(Option<PathBuf>),
}

/// How often a running separation is checked on (for pausing and stopping).
const STEMS_POLL: Duration = Duration::from_millis(250);

impl StemsWorker {
    fn spawn(
        events: mpsc::Sender<WorkerEvent>,
        stop: Arc<AtomicBool>,
        paused: Arc<AtomicBool>,
        log: PathBuf,
    ) -> std::io::Result<Self> {
        let (jobs, inbox) = mpsc::channel();
        std::thread::Builder::new()
            .name("stems".into())
            .spawn(move || {
                // The analyzer inherits this thread's priority.
                lowest_priority();
                let mut analyzer = None;
                let mut said_missing = false;
                let mut waiting: VecDeque<PathBuf> = VecDeque::new();
                while !stop.load(Ordering::Relaxed) {
                    let job = match waiting.is_empty() {
                        true => match inbox.recv_timeout(DRIVE_POLL_INTERVAL) {
                            Ok(job) => Some(job),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => return,
                        },
                        false => inbox.try_recv().ok(),
                    };
                    match job {
                        Some(StemsJob::Analyzer(path)) => {
                            analyzer = path;
                            said_missing = false;
                            continue;
                        }
                        Some(StemsJob::Separate(path)) => {
                            if !waiting.contains(&path) {
                                waiting.push_back(path);
                            }
                            continue;
                        }
                        None => {}
                    }
                    if paused.load(Ordering::Relaxed) {
                        std::thread::sleep(STEMS_POLL);
                        continue;
                    }
                    let Some(path) = waiting.pop_front() else {
                        continue;
                    };
                    if dj_loader::stems_path(&path).is_file() {
                        continue;
                    }
                    let Some(script) = find_analyzer(analyzer.as_deref()) else {
                        if !said_missing {
                            said_missing = true;
                            let _ = events.send(WorkerEvent::Problem(
                                "Stems are on, but the offline analyzer (tools/analyze/analyze.py) \
                                 wasn't found: set analyzer = \"...\" under [analysis] in \
                                 settings.toml"
                                    .to_string(),
                            ));
                        }
                        waiting.clear();
                        continue;
                    };
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let left = match waiting.len() {
                        0 => String::new(),
                        n => format!(", {n} more waiting"),
                    };
                    let _ = events.send(WorkerEvent::Status(format!(
                        "Separating stems: {name} (a few minutes{left})…"
                    )));
                    let result = separate(&script, &path, &log, &stop, &paused);
                    let _ = events.send(WorkerEvent::Status(String::new()));
                    match result {
                        Ok(()) => {
                            let _ = events.send(WorkerEvent::StemsReady(path));
                        }
                        Err(err) if stop.load(Ordering::Relaxed) => {
                            tracing::debug!("stems stopped: {err}");
                        }
                        Err(err) => {
                            tracing::warn!("stems for {}: {err}", path.display());
                            let _ = events.send(WorkerEvent::Problem(format!(
                                "Couldn't separate stems for {name}: {err} (see {})",
                                log.display()
                            )));
                        }
                    }
                }
            })?;
        Ok(Self { jobs })
    }

    fn queue(&self, path: PathBuf) {
        let _ = self.jobs.send(StemsJob::Separate(path));
    }

    fn set_analyzer(&self, path: Option<PathBuf>) {
        let _ = self.jobs.send(StemsJob::Analyzer(path));
    }
}

/// The offline analyzer script: `configured` if given, else `$DJ_ANALYZER`, else
/// `tools/analyze/analyze.py` in a folder above the app (a build in the source tree),
/// else `analyze/analyze.py` in the app's data folder.
pub fn find_analyzer(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return path.is_file().then(|| path.to_path_buf());
    }
    if let Some(path) = std::env::var_os("DJ_ANALYZER").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let beside_app = std::env::current_exe().ok().and_then(|exe| {
        exe.ancestors()
            .skip(1)
            .map(|dir| dir.join("tools/analyze/analyze.py"))
            .find(|p| p.is_file())
    });
    // Not `data_dir()` on macOS: the documented place is the same on every Unix.
    let data = match cfg!(target_os = "macos") {
        true => dj_platform::home().map(|home| home.join(".local/share/dj")),
        false => Some(dj_platform::data_dir()),
    };
    let installed = data
        .map(|data| data.join("analyze/analyze.py"))
        .filter(|p| p.is_file());
    beside_app.or(installed)
}

/// Run the analyzer's stem separation on `track`, appending its output to `log`.
/// Paused (SIGSTOP) while `paused` is set, killed when `stop` is.
fn separate(
    script: &Path,
    track: &Path,
    log: &Path,
    stop: &AtomicBool,
    paused: &AtomicBool,
) -> Result<(), String> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("can't open {}: {e}", log.display()))?;
    let _ = writeln!(file, "\n== {} ==", track.display());
    let stderr = file.try_clone().map_err(|e| e.to_string())?;
    let mut child = dj_platform::background_command(dj_platform::PYTHON)
        .arg(script)
        .arg("--stems-only")
        .arg(track)
        .stdin(std::process::Stdio::null())
        .stdout(file)
        .stderr(stderr)
        .spawn()
        .map_err(|e| format!("can't run {}: {e}", dj_platform::PYTHON))?;
    let mut stopped = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => return Err(format!("the analyzer failed ({status})")),
            Ok(None) => {}
            Err(err) => return Err(err.to_string()),
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("stopped".into());
        }
        let pause = paused.load(Ordering::Relaxed);
        if pause != stopped {
            stopped = pause;
            dj_platform::pause_child(&child, pause);
        }
        std::thread::sleep(STEMS_POLL);
    }
    match dj_loader::stems_path(track).is_file() {
        true => Ok(()),
        false => Err("the analyzer wrote no stems file".into()),
    }
}

/// The in-app analysis in library terms (seconds, pitch classes).
pub fn to_library(analysis: &Analysis) -> TrackAnalysis {
    let rate = analysis.sample_rate as f64;
    let grid = trusted_grid(analysis);
    TrackAnalysis {
        bpm: grid.map(|g| g.bpm(analysis.sample_rate)),
        grid_anchor: grid.map(|g| g.anchor / rate),
        key: analysis
            .key
            .map(|k| (k.key.tonic, matches!(k.key.mode, dj_analysis::Mode::Minor))),
    }
}

/// The in-app grid, if the analysis is sure enough of it.
pub fn trusted_grid(analysis: &Analysis) -> Option<BeatGrid> {
    analysis
        .grid
        .filter(|g| g.confidence >= MIN_GRID_CONFIDENCE)
        .map(|g| g.grid)
}

/// An audio file to list in the library (stems files are audio but belong to their
/// track).
fn is_audio(path: &Path) -> bool {
    !dj_loader::is_stems_file(path)
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| dj_loader::AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// All audio files under `dir`, skipping hidden files and folders (macOS `._` files,
/// `.Trashes` and the like).
fn collect_audio(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_audio(&path, out),
            Ok(kind) if kind.is_file() && is_audio(&path) => out.push(path),
            _ => {}
        }
    }
}

fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Mounted removable drives.
fn removable_drives() -> Vec<Source> {
    dj_platform::removable_drives()
        .into_iter()
        .map(|path| Source {
            // A Windows drive (`E:\`) has no file name.
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            path,
            removable: true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits up to 60 s for `done` to hold, polling the library.
    fn wait_for(library: &Library, done: impl Fn(&Library) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if done(library) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn analyses_only_what_is_asked_for_unless_automatic() {
        let dir = std::env::temp_dir().join(format!("dj-worker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("music")).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data");
        for name in ["tone-44k1-stereo.flac", "tone-48k-mono.mp3"] {
            std::fs::copy(fixture.join(name), dir.join("music").join(name)).unwrap();
        }
        let database = dir.join("library.db");
        let settings = AnalysisSettings {
            key: false,
            ..AnalysisSettings::default()
        };
        let worker =
            LibraryWorker::spawn(database.clone(), vec![dir.join("music")], settings.clone())
                .unwrap();
        let library = Library::open(&database).unwrap();
        assert!(wait_for(&library, |l| l
            .tracks()
            .is_ok_and(|t| t.len() == 2)));
        // Scanned, and left alone: automatic analysis is off.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(
            library
                .needing_analysis(ANALYSIS_VERSION, 10)
                .unwrap()
                .len(),
            2
        );

        let flac = dj_platform::canonicalize(&dir.join("music/tone-44k1-stereo.flac")).unwrap();
        worker.analyse(vec![flac.clone()], true);
        assert!(wait_for(&library, |l| {
            l.needing_analysis(ANALYSIS_VERSION, 10)
                .is_ok_and(|left| left.len() == 1 && !left.contains(&flac))
        }));
        let track = library.track(&flac).unwrap().unwrap();
        assert_eq!(track.analysis_source, Some(AnalysisSource::App));
        assert_eq!(track.analysis_version, Some(ANALYSIS_VERSION));

        // Automatic: the rest follows by itself.
        worker.set_settings(AnalysisSettings {
            auto: true,
            ..settings
        });
        assert!(wait_for(&library, |l| {
            l.needing_analysis(ANALYSIS_VERSION, 10)
                .is_ok_and(|left| left.is_empty())
        }));
        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_can_be_swapped_while_running() {
        let dir = std::env::temp_dir().join(format!("dj-folders-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/tone-44k1-stereo.flac");
        for name in ["a", "b"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::copy(&fixture, dir.join(name).join(format!("{name}.flac"))).unwrap();
        }
        let database = dir.join("library.db");
        let worker = LibraryWorker::spawn(
            database.clone(),
            vec![dir.join("a")],
            AnalysisSettings::default(),
        )
        .unwrap();
        let library = Library::open(&database).unwrap();
        let names = |l: &Library| -> Vec<String> {
            let tracks = l.tracks().unwrap_or_default();
            let mut names: Vec<String> = tracks
                .iter()
                .filter_map(|t| Some(t.path.file_name()?.to_string_lossy().into_owned()))
                .collect();
            names.sort();
            names
        };
        assert!(wait_for(&library, |l| names(l) == ["a.flac"]));
        worker.set_folders(vec![dir.join("a"), dir.join("b")]);
        assert!(wait_for(&library, |l| names(l) == ["a.flac", "b.flac"]));
        worker.set_folders(vec![dir.join("b")]);
        assert!(wait_for(&library, |l| names(l) == ["b.flac"]));
        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn collects_audio_and_skips_hidden_files() {
        let dir = std::env::temp_dir().join(format!("dj-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        for name in [
            "a.mp3",
            "sub/b.FLAC",
            "notes.txt",
            "._a.mp3",
            ".hidden/c.mp3",
        ] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let mut found = Vec::new();
        collect_audio(&dir, &mut found);
        let names: Vec<&Path> = found
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap())
            .collect();
        assert_eq!(names, [Path::new("a.mp3"), Path::new("sub/b.FLAC")]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
