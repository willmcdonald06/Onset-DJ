// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Separate a track into its stems file, as the app does.
//!
//!     cargo run --release -p dj-loader --example separate -- model.safetensors track.mp3 [SECONDS]
//!
//! starting SECONDS into the track; with GPU set, on the first graphics card; with
//! QUALITY=fast or best at that quality.

#![allow(clippy::print_stdout)]

use std::path::Path;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    anyhow::ensure!(args.len() >= 3, "usage: separate <model> <track>");
    let quality = match std::env::var("QUALITY").as_deref() {
        Ok("fast") => dj_separate::Quality::Fast,
        Ok("best") => dj_separate::Quality::Best,
        _ => dj_separate::Quality::Standard,
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let separator = {
        let device =
            match std::env::var_os("GPU").and_then(|_| dj_separate::cards().into_iter().next()) {
                Some(card) => dj_separate::Device::Gpu(card),
                None => dj_separate::Device::Cpu,
            };
        dj_separate::Separator::new(Path::new(&args[1]), &device, quality, threads, 1, || ())?
    };
    let started = Instant::now();
    let track = Path::new(&args[2]);
    let focus = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let mut job = dj_loader::StemJob::start(track, 48_000, quality, &mut || true)?;
    println!("decoded: {:.2?}", started.elapsed());
    loop {
        let progress = job.step(&separator, focus, false, || true)?;
        let lead = job.lead(focus);
        println!(
            "{:.2?}: {lead:.1} s from {focus} s on, {progress:?}",
            started.elapsed()
        );
        if progress == dj_loader::Progress::Done {
            break;
        }
    }
    let stems = dj_loader::stems_path(track);
    let size = std::fs::metadata(&stems)?.len() as f64 / 1e6;
    println!("{:.1?}, {size:.1} MB", started.elapsed());
    Ok(())
}
