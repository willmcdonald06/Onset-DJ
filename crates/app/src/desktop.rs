// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop program: the command line, and running without a window.

use std::time::Duration;

use anyhow::Context as _;
use dj_engine::{Command, DeckAction, DeckId};
use dj_loader::{LoadEvent, Loader};

use crate::cli::{self, Cli, Mode};
use crate::{
    Running, SettingsFiles, build_frontend, frontend, log_load_event, log_stats, run_window, start,
    themes_folder,
};

/// The desktop program: does what the command line asks, which is usually to open the
/// window.
pub fn main() -> anyhow::Result<()> {
    dj_platform::attach_console();
    crate::log_to_stderr();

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
            ref drags,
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
                    drags: drags.clone(),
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
        Mode::Window => run_window(&cli, &files, None),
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
    /// Drags from one point to another, each with its own finger, together.
    drags: Vec<((i32, i32), (i32, i32))>,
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
        drags,
        right_click,
        hover,
    }: Gestures,
) -> anyhow::Result<()> {
    use dj_ui::{Delegate as _, Input, Key, PointerId};
    let id = PointerId::Mouse;
    let mut offscreen = dj_ui::Offscreen::new().context("starting offscreen rendering")?;
    let started = std::time::Instant::now();
    let deadline = started + duration;
    let mut typed = keys.is_empty();
    let mut dragged = drags.is_empty() && right_click.is_none();
    let mut released = drags.is_empty() && right_click.is_none();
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
            // Every finger goes down before any moves, so they drag together.
            let fingers = || (0..).map(PointerId::Touch).zip(&drags);
            for (id, &((x, y), _)) in fingers() {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerDown { id, x, y });
            }
            for step in 1..=10 {
                let t = step as f32 / 10.0;
                for (id, &((x1, y1), (x2, y2))) in fingers() {
                    let (x1, y1, x2, y2) = (x1 as f32, y1 as f32, x2 as f32, y2 as f32);
                    let (x, y) = (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
                    frontend.on_input(Input::PointerMove { id, x, y });
                }
            }
        }
        if dragged && !released && started.elapsed() >= duration * 3 / 4 {
            released = true;
            for (id, &(_, (x, y))) in (0..).map(PointerId::Touch).zip(&drags) {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerUp { id, x, y });
            }
            if let Some((x, y)) = right_click {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerMove { id, x, y });
                frontend.on_input(Input::SecondaryDown { x, y });
                // The menu needs a frame drawn before it can be hovered.
                let _ = frontend.scene(size);
            }
            if let Some((x, y)) = hover {
                let (x, y) = (x as f32, y as f32);
                frontend.on_input(Input::PointerMove { id, x, y });
            }
        }
        frontend.tick();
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
