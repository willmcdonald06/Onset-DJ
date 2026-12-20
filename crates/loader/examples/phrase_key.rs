// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! An answer key for phrase analysis, corrected by ear, and a score against it.
//!
//! `cargo run --release -p dj-loader --example phrase_key -- write LIST DIR` writes one
//! text file per track in LIST (one path per line) into DIR, filled in with what the
//! analysis finds now: a line per section, the bar it comes after (numbered as on the
//! app's waveform: `32 drop` is a drop from the line labelled 33, the way DJs count a
//! 32-bar intro; `0` is the start of the track) and its name. A file that already exists is never overwritten.
//!
//! Someone listens in the app, corrects the lines, and changes `checked: no` to
//! `checked: yes`. If they fix the beatgrid in the app, the bar numbers they write are
//! on that grid: it is read from the library when scoring.
//!
//! `… phrase_key -- score DIR` scores the analysis as it is now against the checked
//! files: section starts found exactly (within half a bar) and within one bar, and the
//! share of bars with the right name. `SPLIT=even|odd` scores half the files (by name),
//! so tuning on one half can be checked on the other. `DETAIL=1` prints each track's
//! sections side by side. `LIBRARY` sets the library database (default: the app's).

#![allow(clippy::print_stdout)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use dj_analysis::phrase::{self, Phrase};
use dj_engine::{BeatGrid, TrackId};

const RATE: u32 = 48_000;
/// Section names in the key; anything else is kept but counts as unknown.
const NAMES: [&str; 6] = ["intro", "groove", "buildup", "drop", "break", "outro"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["write", list, dir] => write(Path::new(list), Path::new(dir)),
        ["score", dir] => score(Path::new(dir)),
        ["grids"] => grids(),
        _ => println!("usage: phrase_key write LIST DIR | phrase_key score DIR"),
    }
}

fn library() -> Option<dj_library::Library> {
    let path = std::env::var_os("LIBRARY").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/dj/library.db"))
    })?;
    path.exists()
        .then(|| dj_library::Library::open(&path).ok())
        .flatten()
}

/// The grid the app shows for `path`: one set by hand, if any, else the analysis's.
fn shown_grid(library: Option<&dj_library::Library>, path: &Path) -> Option<BeatGrid> {
    let (bpm, anchor) = library?.user_grid(path).ok()??;
    Some(BeatGrid::from_bpm(bpm, anchor * RATE as f64, RATE))
}

/// The bar number the app's waveform shows for the bar `frame` is in.
fn bar_number(grid: &BeatGrid, frame: f64) -> i64 {
    (grid.beat_at(frame) / 4.0).floor() as i64 + 1
}

/// The frame where bar `bar` (as numbered on the waveform) starts.
fn bar_frame(grid: &BeatGrid, bar: i64) -> f64 {
    grid.frame_of((bar - 1) as f64 * 4.0)
}

struct Analysed {
    frames: f64,
    grid: BeatGrid,
    phrases: Vec<Phrase>,
}

fn analyse(path: &Path, grid: Option<BeatGrid>) -> Option<Analysed> {
    let cancel = AtomicBool::new(false);
    let mut track = None;
    dj_loader::decode_file(path, TrackId(1), RATE, &cancel, &mut |t, _| track = Some(t)).ok()?;
    let track = track?;
    let analysis = dj_analysis::analyze(&track);
    let grid = grid.or(analysis.grid.map(|g| g.grid))?;
    Some(Analysed {
        frames: analysis.frames as f64,
        grid,
        phrases: phrase::phrases(&analysis, &grid),
    })
}

/// Run `f` over `items` on every core.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Option<R> + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(16);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Some(r) = f(item) {
                        out.lock().unwrap().push(r);
                    }
                }
            });
        }
    });
    out.into_inner().unwrap()
}

/// The answer file's name: the track's, with its folder's when `with_folder` (for
/// tracks whose names aren't unique, like vinyl rips' A1, B2…).
fn file_name(path: &Path, with_folder: bool) -> String {
    let mut stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if with_folder {
        if let Some(folder) = path.parent().and_then(Path::file_name) {
            stem = format!("{} - {stem}", folder.to_string_lossy());
        }
    }
    let clean: String = stem
        .chars()
        .map(|c| match c.is_alphanumeric() || " -_.()&,'".contains(c) {
            true => c,
            false => '_',
        })
        .collect();
    format!("{}.txt", clean.trim())
}

/// For every track whose beatgrid was set by hand, whether the analysis now finds the
/// same tempo and bar lines.
fn grids() {
    let Some(library) = library() else {
        println!("no library");
        return;
    };
    let tracks: Vec<(PathBuf, BeatGrid)> = library
        .tracks()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| {
            let g = shown_grid(Some(&library), &t.path)?;
            Some((t.path, g))
        })
        .collect();
    drop(library);
    let results = parallel(&tracks, |(path, hand)| {
        let a = analyse(path, None)?;
        let same_tempo = (a.grid.bpm(RATE) - hand.bpm(RATE)).abs() < 0.05;
        let beats = (a.grid.anchor - hand.anchor) / hand.period;
        let bar = beats.rem_euclid(4.0);
        let off = bar.min(4.0 - bar);
        let verdict = match (same_tempo, off < 0.1, (beats - beats.round()).abs() < 0.1) {
            (false, _, _) => "tempo differs",
            (true, true, _) => "same bar lines",
            (true, false, true) => "bar 1 differs",
            _ => "beats differ",
        };
        println!(
            "{verdict:<15} analysis {:.2} BPM, by hand {:.2}: {}",
            a.grid.bpm(RATE),
            hand.bpm(RATE),
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        );
        Some(())
    });
    println!("{} tracks with a grid set by hand", results.len());
}

fn write(list: &Path, dir: &Path) {
    std::fs::create_dir_all(dir).expect("answer key folder");
    let paths: Vec<PathBuf> = std::fs::read_to_string(list)
        .expect("track list")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect();
    let library = library();
    let grids: Vec<(PathBuf, Option<BeatGrid>)> = paths
        .into_iter()
        .map(|p| {
            let g = shown_grid(library.as_ref(), &p);
            (p, g)
        })
        .collect();
    let mut seen = std::collections::HashMap::new();
    for (p, _) in &grids {
        *seen.entry(file_name(p, false)).or_insert(0) += 1;
    }
    let written = parallel(&grids, |(path, grid)| {
        let out = dir.join(file_name(path, seen[&file_name(path, false)] > 1));
        if out.exists() {
            println!("kept    {}", out.display());
            return None;
        }
        let Some(a) = analyse(path, *grid) else {
            println!("no grid {}", path.display());
            return None;
        };
        let mut text = format!(
            "# {}\n\
             # Each line: the bar a section comes after, then its name. \"32 drop\" means the\n\
             # drop starts right after bar 32 (at the line labelled 33). 0 is the start.\n\
             # Names: intro, groove, buildup, drop, break, outro, or ? if unsure.\n\
             # Change, add or delete lines; when the whole track is right, set checked: yes.\n\
             # If the beatgrid is wrong, fix it in the app first and write grid: fixed.\n\
             # A track with no real structure: set checked: skip.\n\
             path: {}\n\
             grid when written: {:.2} BPM, bar 1 at {:.3} s\n\
             grid: ok\n\
             checked: no\n\n",
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default(),
            path.display(),
            a.grid.bpm(RATE),
            bar_frame(&a.grid, 1) / RATE as f64,
        );
        // Neighbours with the same name are one section in the key.
        let mut last = None;
        for p in &a.phrases {
            let name = p.section.name().to_lowercase();
            if last.as_ref() == Some(&name) {
                continue;
            }
            let bar = bar_number(&a.grid, p.start.max(0.0) + a.grid.period * 0.5).max(1) - 1;
            text += &format!("{bar:<5} {name}\n");
            last = Some(name);
        }
        std::fs::write(&out, text).expect("write answer file");
        println!("wrote   {}", out.display());
        Some(())
    });
    println!("\n{} files written into {}", written.len(), dir.display());
}

struct Key {
    file: String,
    path: PathBuf,
    /// The grid it was written on, and whether the grid was marked wrong.
    grid: BeatGrid,
    grid_fixed: bool,
    sections: Vec<(i64, String)>,
}

fn parse(file: &Path) -> Option<Key> {
    let text = std::fs::read_to_string(file).ok()?;
    let (mut path, mut grid, mut checked, mut fixed) = (None, None, false, false);
    let mut sections = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(v) = line.strip_prefix("path:") {
            path = Some(PathBuf::from(v.trim()));
        } else if let Some(v) = line.strip_prefix("grid when written:") {
            let n: Vec<f64> = v
                .split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .filter_map(|s| s.parse().ok())
                .collect();
            if let [bpm, _, at, ..] | [bpm, at] = n.as_slice() {
                grid = Some(BeatGrid::from_bpm(*bpm, at * RATE as f64, RATE));
            }
        } else if let Some(v) = line.strip_prefix("grid:") {
            fixed = !v.trim().eq_ignore_ascii_case("ok");
        } else if let Some(v) = line.strip_prefix("checked:") {
            checked = v.trim().eq_ignore_ascii_case("yes");
        } else if let Some((bar, name)) = line.split_once(char::is_whitespace) {
            if let Ok(bar) = bar.parse::<i64>() {
                sections.push((bar, name.trim().to_lowercase()));
            }
        }
    }
    sections.sort_by_key(|s| s.0);
    // Lines name the bar a section comes after; the first (0 or 1) is the start.
    for (i, s) in sections.iter_mut().enumerate() {
        s.0 = match i == 0 && s.0 <= 1 {
            true => 1,
            false => s.0 + 1,
        };
    }
    (checked && !sections.is_empty()).then_some(Key {
        file: file.file_name()?.to_string_lossy().into_owned(),
        path: path?,
        grid: grid?,
        grid_fixed: fixed,
        sections,
    })
}

struct TrackScore {
    file: String,
    truth: usize,
    found: usize,
    exact: usize,
    near: usize,
    labelled: usize,
    bars: usize,
    grid_fixed: bool,
}

/// Pairs of boundaries (seconds) within `tolerance` of each other, one to one.
fn matches(truth: &[f64], found: &[f64], tolerance: f64) -> usize {
    let mut used = vec![false; found.len()];
    let mut n = 0;
    for &t in truth {
        let best = found
            .iter()
            .enumerate()
            .filter(|(i, f)| !used[*i] && (*f - t).abs() <= tolerance)
            .min_by(|a, b| (a.1 - t).abs().total_cmp(&(b.1 - t).abs()));
        if let Some((i, _)) = best {
            used[i] = true;
            n += 1;
        }
    }
    n
}

/// Score `phrases` (found in a track `frames` long) against `key`.
fn evaluate(
    key: &Key,
    truth_grid: &BeatGrid,
    frames: f64,
    phrases: &[Phrase],
    detail: bool,
) -> TrackScore {
    let sr = RATE as f64;
    let bar_seconds = truth_grid.period * 4.0 / sr;
    let truth: Vec<(f64, &str)> = key
        .sections
        .iter()
        .map(|(bar, name)| ((bar_frame(truth_grid, *bar) / sr).max(0.0), name.as_str()))
        .collect();
    // Boundaries: every section start but the first.
    let truth_starts: Vec<f64> = truth.iter().skip(1).map(|t| t.0).collect();
    let mut found_sections: Vec<(f64, String)> = Vec::new();
    for p in phrases {
        let name = p.section.name().to_lowercase();
        found_sections.push((p.start.max(0.0) / sr, name));
    }
    let found_starts: Vec<f64> = found_sections.iter().skip(1).map(|f| f.0).collect();
    let exact = matches(&truth_starts, &found_starts, bar_seconds * 0.5);
    let near = matches(&truth_starts, &found_starts, bar_seconds * 1.5);
    // Names, bar by bar over the key's bars.
    let end = frames / sr;
    let name_at = |list: &[(f64, &str)], t: f64| -> Option<String> {
        list.iter()
            .rev()
            .find(|s| s.0 <= t)
            .map(|s| s.1.to_string())
    };
    let found_list: Vec<(f64, &str)> = found_sections
        .iter()
        .map(|(t, n)| (*t, n.as_str()))
        .collect();
    let (mut labelled, mut bars) = (0, 0);
    let mut t = truth.first().map_or(0.0, |s| s.0) + bar_seconds / 2.0;
    while t < end {
        if let Some(want) = name_at(&truth, t).filter(|n| NAMES.contains(&n.as_str())) {
            bars += 1;
            if name_at(&found_list, t).as_ref() == Some(&want) {
                labelled += 1;
            }
        }
        t += bar_seconds;
    }
    if detail {
        let show = |list: &[(f64, &str)]| -> String {
            list.iter()
                .map(|(t, n)| {
                    format!(
                        "{}:{n}",
                        bar_number(truth_grid, t * sr + truth_grid.period * 0.5)
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!(
            "{}\n  key   {}\n  found {}",
            key.file,
            show(&truth),
            show(&found_list)
        );
    }
    TrackScore {
        file: key.file.clone(),
        truth: truth_starts.len(),
        found: found_starts.len(),
        exact,
        near,
        labelled,
        bars,
        grid_fixed: key.grid_fixed,
    }
}

fn score(dir: &Path) {
    let split = std::env::var("SPLIT").unwrap_or_default();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("answer key folder")
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    files.sort();
    let files: Vec<PathBuf> = files
        .into_iter()
        .enumerate()
        .filter(|(i, _)| match split.as_str() {
            "even" => i % 2 == 0,
            "odd" => i % 2 == 1,
            _ => true,
        })
        .map(|(_, p)| p)
        .collect();
    let keys: Vec<Key> = files.iter().filter_map(|f| parse(f)).collect();
    if keys.is_empty() {
        println!(
            "No checked files in {} yet (set checked: yes in a file).",
            dir.display()
        );
        return;
    }
    let library = library();
    // The grid the key's bar numbers are on, and one set by hand for the analysis.
    let keys: Vec<(Key, BeatGrid, Option<BeatGrid>)> = keys
        .into_iter()
        .map(|k| {
            let hand = shown_grid(library.as_ref(), &k.path);
            let truth = hand.unwrap_or(k.grid);
            (k, truth, hand)
        })
        .collect();
    let detail = std::env::var_os("DETAIL").is_some();
    // The analysis as it is now, on its own grid (unless the grid was set by hand).
    let indices: Vec<usize> = (0..keys.len()).collect();
    let mut found = parallel(&indices, |&i| {
        Some((i, analyse(&keys[i].0.path, keys[i].2)?))
    });
    found.sort_by_key(|f| f.0);
    let analysed: Vec<(&Key, BeatGrid, Analysed)> = found
        .into_iter()
        .map(|(i, a)| (&keys[i].0, keys[i].1, a))
        .collect();
    let mut scores: Vec<TrackScore> = analysed
        .iter()
        .map(|(key, truth_grid, a)| evaluate(key, truth_grid, a.frames, &a.phrases, detail))
        .collect();
    scores.sort_by(|a, b| a.file.cmp(&b.file));
    let f = |hits: usize, truth: usize, found: usize| -> f64 {
        match truth + found {
            0 => 1.0,
            n => 2.0 * hits as f64 / n as f64,
        }
    };
    println!("\n exact  ±1 bar  names  grid   track");
    for s in &scores {
        println!(
            "{:>5.0}% {:>6.0}% {:>5.0}%  {:<6} {}",
            f(s.exact, s.truth, s.found) * 100.0,
            f(s.near, s.truth, s.found) * 100.0,
            s.labelled as f64 / s.bars.max(1) as f64 * 100.0,
            match s.grid_fixed {
                true => "fixed",
                false => "ok",
            },
            s.file
        );
    }
    let sum = |g: fn(&TrackScore) -> usize| scores.iter().map(g).sum::<usize>();
    let (truth, found) = (sum(|s| s.truth), sum(|s| s.found));
    let perfect = scores
        .iter()
        .filter(|s| s.exact == s.truth && s.found == s.truth && s.labelled == s.bars)
        .count();
    println!(
        "\n{} tracks. Section starts: {:.1}% exact, {:.1}% within a bar ({} in the key, {} found). \
         Names right on {:.1}% of bars. Fully right: {} ({:.0}%).",
        scores.len(),
        f(sum(|s| s.exact), truth, found) * 100.0,
        f(sum(|s| s.near), truth, found) * 100.0,
        truth,
        found,
        sum(|s| s.labelled) as f64 / sum(|s| s.bars).max(1) as f64 * 100.0,
        perfect,
        perfect as f64 / scores.len() as f64 * 100.0,
    );
}
