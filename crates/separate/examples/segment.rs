// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Check the separator against the Python original, on one segment.
//!
//!     cargo run --release -p dj-separate --example segment -- model.safetensors in.f32 out.f32 [THREADS [CARD [QUALITY]]]
//!
//! `in.f32` is a segment of raw 32-bit float stereo at 44.1 kHz, planar (all left, then
//! all right), and `out.f32` what Demucs makes of it: `[stem][channel][frame]`, drums,
//! bass, other, vocals.

#![allow(clippy::print_stdout)]

use std::path::Path;
use std::time::Instant;

use dj_separate::{CHANNELS, Device, Job, Quality, Separator};

fn floats(path: &str) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("readable file");
    let (values, _) = bytes.as_chunks::<4>();
    values.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads = args.get(4).and_then(|n| n.parse().ok()).unwrap_or(threads);
    let started = Instant::now();
    let cards = dj_separate::cards();
    println!("{cards:#?}");
    // `0`, `1` and so on: that graphics card.
    let device = match args.get(5).and_then(|n| n.parse::<usize>().ok()) {
        Some(n) => Device::Gpu(cards[n].clone()),
        None => Device::Cpu,
    };
    let quality = match args.get(6).map(String::as_str) {
        Some("fast") => Quality::Fast,
        Some("best") => Quality::Best,
        _ => Quality::Standard,
    };
    let model = Path::new(&args[1]);
    let separator = Separator::new(model, &device, quality, threads, 1, || ()).expect("model");
    println!("loaded in {:.2?}, {threads} threads", started.elapsed());
    let planar = floats(&args[2]);
    let frames = planar.len() / 2;
    let track: Vec<f32> = (0..frames)
        .flat_map(|i| [planar[i], planar[frames + i]])
        .collect();
    let expected = floats(&args[3]);
    let mut out = vec![0.0; frames.next_multiple_of(quality.unit()) * CHANNELS];
    let mut job = Job::new(track, quality);
    let mut assembler = None;
    // Milliseconds in each layer.
    let mut lap = Instant::now();
    loop {
        let started = Instant::now();
        let segment = job.step(&separator, 0, false, || {
            print!("{:.0} ", lap.elapsed().as_secs_f64() * 1e3);
            lap = Instant::now();
            true
        });
        let Some(segment) = segment.expect("separated") else {
            break;
        };
        println!("segment in {:.2?}", started.elapsed());
        if segment.pass > 0 {
            continue;
        }
        let assembler = assembler
            .get_or_insert_with(|| job.assembler(0, quality.unit(), CHANNELS).expect("started"));
        for (unit, audio) in assembler.add(segment.index, &segment.audio) {
            let at = unit * quality.unit() * CHANNELS;
            out[at..at + audio.len()].copy_from_slice(&audio);
        }
    }
    // Only the part that the second segment doesn't fade into is the same in both.
    let compare = frames * 3 / 4;
    for (stem, (name, model)) in [("vocals", 3), ("melody", 2), ("bass", 1), ("drums", 0)]
        .iter()
        .enumerate()
    {
        let (mut signal, mut error) = (0.0f64, 0.0f64);
        for c in 0..2 {
            for i in 0..compare {
                let e = expected[(model * 2 + c) * frames + i];
                signal += f64::from(e).powi(2);
                error += f64::from(e - out[i * CHANNELS + stem * 2 + c]).powi(2);
            }
        }
        println!(
            "{name}: {:.1} dB difference",
            10.0 * (error / signal).log10()
        );
    }
}
