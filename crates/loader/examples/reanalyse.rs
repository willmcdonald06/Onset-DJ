// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Re-analyse every track in a library whose analysis is older than the analyser,
//! without the app: `cargo run --release -p dj-loader --example reanalyse -- [LIBRARY]`
//! (default: the app's library). Meant to run at low priority (`nice -n 19`) while the
//! app is in use; `THREADS` sets how many tracks are analysed at once (default 4).
//!
//! Only the beatgrid and key are stored, as the app stores them. Grids set by hand and
//! analyses from sidecar files are left alone, and so are stems. Files that can't be
//! read are skipped, not marked.

#![allow(clippy::print_stdout)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use dj_analysis::{ANALYSIS_VERSION, Parts};
use dj_library::{AnalysisSource, Library, TrackAnalysis};

/// The same as the app's (crates/app/src/library_worker.rs).
const RATE: u32 = 48_000;
const MIN_GRID_CONFIDENCE: f64 = 0.18;

fn main() {
    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join(".local/share/dj/library.db")
        });
    let threads: usize = std::env::var("THREADS")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(4);
    let mut library = Library::open(&path).expect("library");
    let todo: Vec<PathBuf> = library
        .tracks()
        .expect("tracks")
        .into_iter()
        .filter(|t| match t.analysis_source {
            Some(AnalysisSource::Sidecar) => false,
            Some(AnalysisSource::App) => t.analysis_version < Some(ANALYSIS_VERSION),
            None => true,
        })
        .map(|t| t.path)
        .filter(|p| p.exists())
        .collect();
    println!(
        "{} tracks to analyse (version {ANALYSIS_VERSION})",
        todo.len()
    );
    let next = AtomicUsize::new(0);
    let (send, receive) = mpsc::channel::<(PathBuf, TrackAnalysis)>();
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            let send = send.clone();
            let (todo, next) = (&todo, &next);
            scope.spawn(move || {
                while let Some(path) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(a) = dj_loader::analyze_file(path, RATE, Parts::ALL) else {
                        continue;
                    };
                    let rate = f64::from(a.sample_rate);
                    let grid = a
                        .grid
                        .filter(|g| g.confidence >= MIN_GRID_CONFIDENCE)
                        .map(|g| g.grid);
                    let stored = TrackAnalysis {
                        bpm: grid.map(|g| g.bpm(a.sample_rate)),
                        grid_anchor: grid.map(|g| g.anchor / rate),
                        key: a
                            .key
                            .map(|k| (k.key.tonic, matches!(k.key.mode, dj_analysis::Mode::Minor))),
                    };
                    if send.send((path.clone(), stored)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        for (done, (path, analysis)) in receive.iter().enumerate() {
            if let Err(err) =
                library.set_app_analysis(&path, &analysis, true, true, ANALYSIS_VERSION)
            {
                println!("{}: {err}", path.display());
            }
            if (done + 1) % 50 == 0 {
                println!("{} of {}", done + 1, todo.len());
            }
        }
    });
    println!("done");
}
