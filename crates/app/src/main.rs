// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! DJ application entry point.
//!
//! Wires the engine, audio output, controllers, library and UI together. Run `dj --help`
//! for options and keys.

// A release build on Windows is a window, with no console behind it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod brand;
mod browser;
mod cli;
mod frontend;
mod import;
mod library_worker;
mod recorder;
mod session;
mod settings;
mod stem_device;
mod stem_model;
mod stem_worker;
mod tracklist;

use std::time::Duration;

use anyhow::Context as _;
use dj_audio_io::{AudioOutput, OpenDevice};
use dj_control::Controller;
use dj_engine::{Command, DeckAction, DeckId, Engine, EngineHandle, EngineParts, EngineSnapshot};
use dj_loader::{LoadEvent, Loader};

use crate::cli::{Cli, Mode};
use crate::settings::Settings;

// Backs the audio-callback allocation check: in debug builds, allocating inside
// `assert_no_alloc` aborts the process. In release builds the check compiles away and the
// system allocator is used directly.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn main() -> anyhow::Result<()> {
    dj_platform::attach_console();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,wgpu_core=warn,wgpu_hal=warn".into()),
        )
        .init();

    let cli = Cli::parse(std::env::args().skip(1))?;
    match cli.mode {
        Mode::Help => {
            cli::print_help();
            return Ok(());
        }
        Mode::Version => {
            cli::print_version();
            return Ok(());
        }
        Mode::Licence => {
            cli::print_licence();
            return Ok(());
        }
        _ => {}
    }
    lock_memory();
    let files = SettingsFiles::load(&cli);

    match cli.mode {
        Mode::Help | Mode::Version | Mode::Licence => Ok(()),
        Mode::WriteTheme { ref name } => {
            let base = match frontend::theme::Theme::built_in(&files.settings.theme) {
                Some(_) => files.settings.theme.as_str(),
                None => "dark",
            };
            let path = frontend::theme::write_new(name, base, &themes_folder(&files.path))
                .map_err(anyhow::Error::msg)?;
            tracing::info!(
                "wrote {}: edit it, and pick \"{name}\" in the settings (or run with --theme {name})",
                path.display()
            );
            Ok(())
        }
        Mode::ListDevices => {
            for name in dj_audio_io::output_device_names()? {
                tracing::info!("output device: {name}");
            }
            Ok(())
        }
        Mode::ListMidi => {
            let (inputs, outputs) = dj_control::port_names()?;
            for name in inputs {
                tracing::info!("MIDI input: {name}");
            }
            for name in outputs {
                tracing::info!("MIDI output: {name}");
            }
            Ok(())
        }
        Mode::MidiMonitor { all } => {
            #[allow(clippy::print_stdout)]
            let mut print = |line: &str| println!("{line}");
            dj_control::monitor::run(cli.control.port.as_deref(), None, all, &mut print)?;
            Ok(())
        }
        Mode::Screenshot {
            ref path,
            millis,
            ref keys,
            size: (width, height, scale),
            drag,
            right_click,
            hover,
        } => {
            let (mut frontend, controller) = build_frontend(&cli, &files)?;
            let size = dj_ui::FrameSize {
                width,
                height,
                scale: scale as f32 / 100.0,
            };
            screenshot(
                &mut frontend,
                path,
                Duration::from_millis(millis),
                keys,
                size,
                Gestures {
                    drag,
                    right_click,
                    hover,
                },
            )?;
            drop(controller);
            Ok(())
        }
        Mode::Headless { seconds } => {
            let mut app = start(&cli, &files.settings)?;
            run_headless(&mut app, !cli.files.is_empty(), seconds)
        }
        Mode::Window => {
            // The frontend owns the audio output (its watchdog can reopen the stream),
            // so audio stops when the UI exits.
            let (frontend, controller) = build_frontend(&cli, &files)?;
            let window = dj_ui::WindowConfig {
                title: brand::NAME.to_string(),
                app_id: brand::APP_ID.to_string(),
                icon: Some((brand::mark(128), 128)),
                fullscreen: cli.fullscreen,
                prefer_wayland: cli.wayland,
                ..Default::default()
            };
            let result = dj_ui::run(window, frontend);
            // Switch the controller's LEDs off.
            drop(controller);
            result
        }
    }
}

/// Keep the app's memory in RAM, so the audio thread never waits for a page to come
/// back from swap or disk (the code it runs included). Only when the system allows
/// locking far more than the app needs (`ulimit -l`, or `LimitMEMLOCK` in a systemd
/// unit): with a small limit, locking new allocations would make them fail. Pages are
/// locked as they are first used, not all at once.
fn lock_memory() {
    #[cfg(target_os = "linux")]
    {
        /// Enough for two long tracks, stems, the sampler and the UI.
        const NEEDED: u64 = 1 << 30;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit writes only into `limit`.
        if unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) } != 0 {
            return;
        }
        let enough = limit.rlim_cur == libc::RLIM_INFINITY || limit.rlim_cur >= NEEDED;
        if !enough {
            tracing::info!(
                "memory not locked (the limit is {} kB; fine on a desktop, set \
                 LimitMEMLOCK=infinity on the DJ unit)",
                limit.rlim_cur / 1024
            );
            return;
        }
        // SAFETY: mlockall takes only flags.
        let flags = libc::MCL_CURRENT | libc::MCL_FUTURE | libc::MCL_ONFAULT;
        match unsafe { libc::mlockall(flags) } {
            0 => tracing::info!("memory locked: the app is never swapped out"),
            _ => tracing::warn!("couldn't lock memory: {}", std::io::Error::last_os_error()),
        }
    }
}

/// Mouse gestures for a screenshot, in pixels.
struct Gestures {
    /// A drag from one point to another.
    drag: Option<((i32, i32), (i32, i32))>,
    right_click: Option<(i32, i32)>,
    hover: Option<(i32, i32)>,
}

/// Drive the frontend at 60 fps without a window for `duration`, then render its scene
/// offscreen at the target panel size and save it as a PNG.
fn screenshot(
    frontend: &mut frontend::Frontend,
    path: &std::path::Path,
    duration: Duration,
    keys: &str,
    size: dj_ui::FrameSize,
    Gestures {
        drag,
        right_click,
        hover,
    }: Gestures,
) -> anyhow::Result<()> {
    use dj_ui::{Delegate as _, Input, Key};
    let mut offscreen = dj_ui::Offscreen::new().context("starting offscreen rendering")?;
    let started = std::time::Instant::now();
    let deadline = started + duration;
    let mut typed = keys.is_empty();
    let mut dragged = drag.is_none() && right_click.is_none();
    let mut released = drag.is_none() && right_click.is_none();
    // Render every frame, as the window would, so caches behave the same.
    let pixels = loop {
        if !typed && started.elapsed() >= duration / 2 {
            typed = true;
            for c in keys.chars() {
                let key = match c {
                    '\t' => Key::Tab,
                    ' ' => Key::Space,
                    '\n' => Key::Enter,
                    '←' => Key::Left,
                    '→' => Key::Right,
                    '↑' => Key::Up,
                    '↓' => Key::Down,
                    c => Key::Char(c),
                };
                frontend.on_input(Input::KeyDown { key, repeat: false });
                frontend.on_input(Input::KeyUp { key });
            }
        }
        if typed && !dragged && started.elapsed() >= duration / 2 {
            dragged = true;
            if let Some(((x1, y1), (x2, y2))) = drag {
                let (x1, y1, x2, y2) = (x1 as f32, y1 as f32, x2 as f32, y2 as f32);
                frontend.on_input(Input::PointerDown { x: x1, y: y1 });
                for step in 1..=10 {
                    let t = step as f32 / 10.0;
                    let (x, y) = (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
                    frontend.on_input(Input::PointerMove { x, y });
                }
            }
        }
        if dragged && !released && started.elapsed() >= duration * 3 / 4 {
            released = true;
            if let Some((_, (x, y))) = drag {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerUp { x, y });
            }
            if let Some((x, y)) = right_click {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerMove { x, y });
                frontend.on_input(Input::SecondaryDown { x, y });
                // The menu needs a frame drawn before it can be hovered.
                let _ = frontend.scene(size);
            }
            if let Some((x, y)) = hover {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerMove { x, y });
            }
        }
        let scene = frontend.scene(size);
        let pixels = offscreen.render(&scene, size.width, size.height)?;
        if std::time::Instant::now() >= deadline {
            break pixels;
        }
        std::thread::sleep(Duration::from_millis(16));
    };
    let file =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), size.width, size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&pixels))
        .context("writing PNG")?;
    tracing::info!("saved screenshot to {}", path.display());
    Ok(())
}

/// Start everything the windowed (or screenshot) app needs.
/// The settings this run uses, and where they came from.
struct SettingsFiles {
    path: std::path::PathBuf,
    /// As saved in the file.
    saved: Settings,
    /// With the command line's overrides.
    settings: Settings,
}

impl SettingsFiles {
    fn load(cli: &Cli) -> Self {
        let path = cli
            .settings_file
            .clone()
            .unwrap_or_else(Settings::default_path);
        let saved = Settings::load(&path);
        let mut settings = saved.clone().with(&cli.overrides);
        if !cli.music.is_empty() {
            settings.music_folders = cli.music.clone();
        }
        Self {
            path,
            saved,
            settings,
        }
    }
}

fn build_frontend(
    cli: &Cli,
    files: &SettingsFiles,
) -> anyhow::Result<(frontend::Frontend, Option<Controller>)> {
    let mut app = start(cli, &files.settings)?;
    let recorder = app.recording.take().and_then(|source| {
        match recorder::Recorder::spawn(source, recordings_folder(cli, &files.settings)) {
            Ok(recorder) => Some(recorder),
            Err(err) => {
                tracing::error!("can't start the recorder: {err}");
                None
            }
        }
    });
    let library_path = cli
        .library
        .clone()
        .unwrap_or_else(dj_library::Library::default_path);
    let library = match open_library(&library_path) {
        Ok(library) => Some(library),
        Err(problem) => {
            app.notices.push(problem);
            None
        }
    };
    let default_session = match cli.mode {
        Mode::Window => Some(library_path.with_file_name("session.toml")),
        _ => None,
    };
    let session = cli
        .session
        .clone()
        .or(default_session)
        .and_then(|path| session::SessionFile::open(&path));
    let worker = match library.is_some() {
        true => match library_worker::LibraryWorker::spawn(
            library_path,
            files.settings.music_folders(),
            files.settings.analysis.clone(),
            app.loader.engine_rate(),
        ) {
            Ok(worker) => Some(worker),
            Err(err) => {
                tracing::error!("can't start the library scanner: {err}");
                None
            }
        },
        false => None,
    };
    let parts = frontend::Parts {
        engine: app.handle,
        loader: app.loader,
        audio: app.audio,
        session,
        restore: cli.files.is_empty(),
        play_on_load: std::array::from_fn(|i| cli.play && cli.files.len() > i),
        library,
        settings: files.settings.clone(),
        saved_settings: files.saved.clone(),
        settings_path: files.path.clone(),
        channels: cli.channels,
        worker,
        controller_events: app.controller_events,
        recorder,
        control_requests: app.controller.as_ref().map(Controller::requests),
        notices: app.notices,
    };
    Ok((frontend::Frontend::new(parts), app.controller))
}

/// The controller settings, with learned MIDI mappings kept in `mappings` next to the
/// settings file.
fn control_settings(cli: &Cli) -> dj_control::ControlSettings {
    let settings = cli
        .settings_file
        .clone()
        .unwrap_or_else(Settings::default_path);
    let folder = settings
        .parent()
        .map(|folder| folder.join("mappings"))
        .unwrap_or_else(|| std::path::PathBuf::from("mappings"));
    dj_control::ControlSettings {
        mappings: Some(folder),
        ..cli.control.clone()
    }
}

/// Theme files live in `themes`, next to the settings file.
pub(crate) fn themes_folder(settings: &std::path::Path) -> std::path::PathBuf {
    settings
        .parent()
        .map(|folder| folder.join("themes"))
        .unwrap_or_else(|| std::path::PathBuf::from("themes"))
}

/// Where recordings go: --recordings, else a Recordings folder in the first music
/// folder (~/Music), else in the home folder.
fn recordings_folder(cli: &Cli, settings: &Settings) -> std::path::PathBuf {
    if let Some(folder) = &cli.recordings {
        return folder.clone();
    }
    let base = match settings.music_folders().into_iter().next() {
        Some(music) => music,
        None => dj_platform::music_dir().unwrap_or_else(|| std::path::PathBuf::from(".")),
    };
    base.join(recorder::RECORDINGS_FOLDER)
}

/// Open the library. Without one the app carries on (hot cues then aren't saved), so a
/// failure is a message for the user.
fn open_library(path: &std::path::Path) -> Result<dj_library::Library, String> {
    match dj_library::Library::open(path) {
        Ok(library) => {
            tracing::info!("library: {}", path.display());
            Ok(library)
        }
        Err(err) => {
            tracing::error!("can't open the library {}: {err}", path.display());
            Err(format!(
                "Couldn't open the library, so nothing will be saved ({err}): {}",
                path.display()
            ))
        }
    }
}

struct Running {
    audio: AudioOutput,
    handle: EngineHandle,
    loader: Loader,
    controller: Option<Controller>,
    /// Browsing and loading from the controller, for the frontend.
    controller_events: std::sync::mpsc::Receiver<dj_control::UiEvent>,
    /// The main output for the recorder; taken when the recorder starts.
    recording: Option<dj_engine::RecordSource>,
    /// Problems on the way up that the user should see.
    notices: Vec<String>,
}

/// The engine setup for `device`: key lock and output mode from the settings. Per-deck
/// output on a device without four channels falls back to the internal mix.
fn engine_config(device: &OpenDevice, settings: &Settings) -> dj_engine::EngineConfig {
    let mut config = device.engine_config();
    config.key_lock = settings.key_lock;
    match dj_engine::OutputRouting::for_mode(settings.output_mode, device.channels()) {
        Some(routing) => config.routing = routing,
        None => tracing::warn!(
            "per-deck outputs need 4 channels and {} has {}; mixing internally",
            device.device_name(),
            device.channels()
        ),
    }
    config
}

/// A started audio output and the engine's other ends.
struct Audio {
    output: AudioOutput,
    handle: EngineHandle,
    control: EngineHandle,
    loader: Loader,
    recording: dj_engine::RecordSource,
}

fn start_audio(audio: &dj_audio_io::AudioSettings, settings: &Settings) -> anyhow::Result<Audio> {
    let device = OpenDevice::open(audio).context("opening audio device")?;
    tracing::info!(
        "audio: {} — {} ch, {} Hz, {:?}, buffer {:?}",
        device.device_name(),
        device.channels(),
        device.sample_rate(),
        device.sample_format(),
        device.buffer_size(),
    );
    let EngineParts {
        engine,
        ui,
        control,
        tracks,
        recording,
    } = Engine::new(engine_config(&device, settings));
    let loader = Loader::spawn(device.sample_rate(), tracks).context("starting loader thread")?;
    let output = device.start(engine).context("starting audio stream")?;
    Ok(Audio {
        output,
        handle: ui,
        control,
        loader,
        recording,
    })
}

/// Start audio as the settings ask. If that can't be done (the saved device is unplugged
/// or busy, or can't run at the saved rate), fall back to the system default rather than
/// refuse to start, and say so. A device named on the command line must work.
fn start_audio_or_fall_back(
    cli: &Cli,
    settings: &Settings,
    notices: &mut Vec<String>,
) -> anyhow::Result<Audio> {
    let wanted = settings.audio(cli.channels);
    let first = match start_audio(&wanted, settings) {
        Ok(audio) => return Ok(audio),
        Err(err) => err,
    };
    if cli.overrides.audio_device.is_some() || cli.channels.is_some() {
        return Err(first);
    }
    tracing::warn!("{first:#}; trying the system default");
    for sample_rate in [wanted.sample_rate, 48_000, 44_100] {
        let fallback = dj_audio_io::AudioSettings {
            device: None,
            sample_rate,
            ..wanted.clone()
        };
        match start_audio(&fallback, settings) {
            Ok(audio) => {
                notices.push(format!(
                    "Using {}: {}. Pick another output in the settings (U).",
                    audio.output.device_name(),
                    first.root_cause(),
                ));
                return Ok(audio);
            }
            Err(err) => tracing::warn!("{err:#}"),
        }
    }
    Err(first)
}

/// Open the audio device, start the engine and loader, and queue the startup files.
fn start(cli: &Cli, settings: &Settings) -> anyhow::Result<Running> {
    let mut notices = Vec::new();
    let Audio {
        output: audio,
        handle,
        control,
        loader,
        recording,
    } = start_audio_or_fall_back(cli, settings, &mut notices)?;
    let (controller_tx, controller_events) = std::sync::mpsc::channel();
    let controller = match cli.no_midi {
        true => None,
        false => Some(
            Controller::spawn(control, control_settings(cli), controller_tx)
                .context("starting control thread")?,
        ),
    };
    let mut handle = handle;
    handle
        .send(Command::SetQuantize(settings.quantize))
        .context("setting quantize")?;
    handle
        .send(Command::SetLoopStartsPlay(settings.loop_starts_play))
        .context("setting how loops start")?;
    for deck in DeckId::ALL {
        let range = DeckAction::SetTempoRange(settings.tempo_range);
        handle
            .send(Command::deck(deck, range))
            .context("setting the tempo range")?;
    }
    for (deck, file) in DeckId::ALL.into_iter().zip(&cli.files) {
        loader.load(deck, file.clone());
    }
    Ok(Running {
        audio,
        handle,
        loader,
        controller,
        controller_events,
        recording: Some(recording),
        notices,
    })
}

fn run_headless(app: &mut Running, play_deck: bool, seconds: u64) -> anyhow::Result<()> {
    if play_deck {
        wait_for_deck_a(&app.loader)?;
        app.handle
            .send(Command::deck(DeckId::A, DeckAction::PlayPause))
            .context("starting deck A")?;
    } else {
        app.handle
            .send(Command::SetToneEnabled(true))
            .context("enabling tone")?;
    }
    let stats = app.audio.stats();
    for tick in 1..=seconds * 10 {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(Err(err)) = app.audio.watchdog() {
            tracing::error!("{err}");
        }
        while let Some(event) = app.loader.try_event() {
            log_load_event(&event);
        }
        if tick % 10 == 0 {
            log_stats(&stats, &mut app.handle);
        }
    }
    Ok(())
}

/// Block until deck A's startup load is playable, logging load events on the way.
fn wait_for_deck_a(loader: &Loader) -> anyhow::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let Some(event) = loader.wait_event(Duration::from_millis(100)) else {
            continue;
        };
        log_load_event(&event);
        match event {
            LoadEvent::Loaded {
                deck: DeckId::A, ..
            } => return Ok(()),
            LoadEvent::Failed {
                deck: DeckId::A,
                path,
                error,
            } => anyhow::bail!("cannot load {}: {error}", path.display()),
            _ => {}
        }
    }
    anyhow::bail!("timed out loading deck A")
}

pub(crate) fn log_load_event(event: &LoadEvent) {
    match event {
        LoadEvent::Loaded {
            deck,
            info,
            path,
            latency,
        } => tracing::info!(
            "deck {deck:?}: loaded {:?} ({} Hz, {} ch) from {}, playable after {latency:.1?}",
            info.title,
            info.source_sample_rate,
            info.source_channels,
            path.display(),
        ),
        LoadEvent::Finished { deck, stats, .. } => tracing::info!(
            "deck {deck:?}: decoded {} frames in {:.1?}{}",
            stats.frames,
            stats.total_time,
            match stats.skipped_packets {
                0 => String::new(),
                n => format!(" ({n} damaged packets skipped)"),
            },
        ),
        LoadEvent::Analyzed {
            deck,
            analysis,
            elapsed,
            ..
        } => tracing::info!(
            "deck {deck:?}: analysed in {elapsed:.1?}: {} kicks{}",
            analysis.kicks.len(),
            match analysis.kick_bpm() {
                Some(bpm) => format!(", about {bpm:.1} BPM between kicks"),
                None => String::new(),
            },
        ),
        LoadEvent::Failed { deck, path, error } => {
            tracing::error!("deck {deck:?}: cannot load {}: {error}", path.display())
        }
        LoadEvent::StemsLoaded {
            deck,
            bytes,
            offset,
            residual_db,
            elapsed,
            ..
        } => tracing::info!(
            "deck {deck:?}: stems loaded in {elapsed:.1?}: {:.0} MB, offset {offset} frames, \
             residual {residual_db:.1} dB",
            *bytes as f64 / 1e6,
        ),
        LoadEvent::SampleLoaded {
            slot,
            path,
            seconds,
            bpm,
        } => tracing::info!(
            "sampler slot {}: {} ({seconds:.1} s{})",
            slot + 1,
            path.display(),
            match bpm {
                Some(bpm) => format!(", {bpm:.1} BPM"),
                None => String::new(),
            }
        ),
        LoadEvent::SampleFailed { slot, path, error } => tracing::warn!(
            "sampler slot {}: can't load {}: {error}",
            slot + 1,
            path.display()
        ),
        LoadEvent::StemsFailed { deck, error, .. } => {
            tracing::warn!("deck {deck:?}: stems not loaded: {error}")
        }
    }
}

pub(crate) fn log_stats(stats: &dj_audio_io::CallbackStats, handle: &mut EngineHandle) {
    let s = stats.snapshot();
    let snapshot = handle.snapshot();
    tracing::info!(
        "callbacks {} (period {} frames), xruns {}, errors {}, last {:?}, max {:?}, peak {:.3}{}",
        s.callbacks,
        s.last_frames,
        s.xruns,
        s.other_errors,
        s.last_duration,
        s.max_duration,
        snapshot.main_peak,
        deck_summary(&snapshot, DeckId::A),
    );
}

fn deck_summary(snapshot: &EngineSnapshot, deck: DeckId) -> String {
    let d = snapshot.deck(deck);
    if d.track.is_none() {
        return String::new();
    }
    let rate = snapshot.sample_rate as f64;
    format!(
        ", deck {deck:?} {:?} {:.1}/{:.1} s, tempo {:+.2}%",
        d.transport,
        d.position as f64 / rate,
        d.length as f64 / rate,
        (d.tempo_rate - 1.0) * 100.0,
    )
}
