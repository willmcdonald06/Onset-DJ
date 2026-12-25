// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Print the phrases the analysis finds in tracks:
//! `cargo run --release -p dj-loader --example phrases -- FILES...`.
//! `BARS=1` prints each bar's features too (for tuning).

#![allow(clippy::print_stdout)]

use std::sync::atomic::AtomicBool;

use dj_engine::TrackId;

const RATE: u32 = 48_000;

fn main() {
    let bars = std::env::var_os("BARS").is_some();
    for path in std::env::args().skip(1) {
        let cancel = AtomicBool::new(false);
        let mut track = None;
        if let Err(err) =
            dj_loader::decode_file(path.as_ref(), TrackId(1), RATE, &cancel, &mut |t, _| {
                track = Some(t)
            })
        {
            println!("{path}: {err}");
            continue;
        }
        let Some(track) = track else { continue };
        let analysis = dj_analysis::analyze(&track);
        let Some(grid) = analysis.grid else {
            println!("{path}: no grid");
            continue;
        };
        println!(
            "\n{path}\n  {:.2} BPM, confidence {:.2}",
            grid.grid.bpm(RATE),
            grid.confidence
        );
        let bar_frames = grid.grid.period * 4.0;
        if bars {
            let (first, features) = dj_analysis::phrase::bars(&analysis, &grid.grid);
            for (i, f) in features.iter().enumerate() {
                let bar = (grid.grid.beat_at(first + i as f64 * bar_frames) / 4.0).round() + 1.0;
                println!(
                    "  bar {bar:>4}  loud {:.3} low {:.3} mid {:.3} high {:.3} kicks {:.2}",
                    f.loudness, f.low, f.mid, f.high, f.kicks
                );
            }
        }
        for p in dj_analysis::phrase::phrases(&analysis, &grid.grid) {
            let bar = (grid.grid.beat_at(p.start) / 4.0).round() + 1.0;
            let at = p.start.max(0.0) / RATE as f64;
            println!(
                "  bar {bar:>4} {:>2}:{:04.1}  {:<8} {:>2} bars",
                (at / 60.0) as u32,
                at % 60.0,
                p.section.name(),
                p.bars
            );
        }
    }
}
