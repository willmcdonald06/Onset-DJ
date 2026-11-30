// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stem separation in plain Rust: takes a track and gives its vocals, melody, bass and
//! drums, with the HTDemucs model. It runs on the CPU, wherever the app does, or on a
//! graphics card. The weights are a separate file (84 MB).
//!
//! A track ([`Job`]) is separated in overlapping segments of 7.8 seconds, in any order,
//! so it can start where it is being listened to. Each takes a second or two of every core, so this belongs on a low-priority thread pool
//! ([`Separator::new`]) and can be paused or stopped between layers, tens of
//! milliseconds apart.
//!
//! Not RT-safe.

mod buffer;
mod gpu;
mod job;
mod layers;
mod math;
mod model;
mod signal;
mod weights;

use std::path::Path;

pub use gpu::{Card, cards};
pub use job::{Assembler, Grid, Job, Segment};
use weights::Weights;

/// The sample rate the model works at.
pub const SAMPLE_RATE: u32 = 44_100;
/// Frames in a segment: 7.8 s.
const SEGMENT: usize = 343_980;
pub const STEMS: usize = 4;
/// Channels in the output: the stems' stereo pairs.
pub const CHANNELS: usize = STEMS * 2;
/// The model gives drums, bass, other and vocals; the app wants vocals, melody
/// ("other"), bass and drums.
const ORDER: [usize; STEMS] = [3, 2, 1, 0];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("can't read the stem model: {0}")]
    Io(#[from] std::io::Error),
    #[error("the stem model is no good: {0}")]
    Model(String),
    #[error("can't start threads: {0}")]
    Threads(String),
    #[error("the graphics card failed: {0}")]
    Gpu(String),
    #[error("stopped")]
    Stopped,
}

/// How much work to put in. Measured against the true stems of MUSDB18's 50 test songs:
/// on 7 s of each, and on those joined into one track, which is harder than real music.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quality {
    /// Segments overlap less, and attention to the bands looks at every other frame.
    /// 0.04 and 0.2 dB worse, 1.4 times as fast.
    Fast,
    #[default]
    Standard,
    /// Three passes, averaged: 2.7 times as long. About 0.1 dB better.
    Best,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Fast, Quality::Standard, Quality::Best];

    /// Units in a segment, of which one overlaps the next.
    const fn segment_units(self) -> usize {
        match self {
            Quality::Fast => 12,
            Quality::Standard | Quality::Best => 4,
        }
    }

    /// Frames in a unit: the pieces in which stems come out.
    pub const fn unit(self) -> usize {
        SEGMENT / self.segment_units()
    }

    /// Passes over the track. All but the first only improve what is there.
    pub const fn passes(self) -> usize {
        match self {
            Quality::Fast | Quality::Standard => 1,
            Quality::Best => 3,
        }
    }

    /// Attention to the bands looks at one in this many frames.
    const fn key_stride(self) -> usize {
        match self {
            Quality::Fast => 2,
            Quality::Standard | Quality::Best => 1,
        }
    }
}

/// What does the work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Cpu,
    Gpu(Card),
}

enum Network {
    Cpu(Box<model::Network>),
    Gpu(gpu::Network),
}

pub struct Separator {
    network: Network,
    quality: Quality,
    signal: signal::Signal,
    full: rayon::ThreadPool,
    quiet: rayon::ThreadPool,
}

impl Drop for Separator {
    fn drop(&mut self) {
        buffer::release();
    }
}

impl Separator {
    /// Load the model at `path` (safetensors). What runs on the CPU does so on `threads`
    /// threads, or on `quiet` of them when asked to keep out of the way. Each thread runs
    /// `setup` first (to lower its priority).
    pub fn new(
        path: &Path,
        device: &Device,
        quality: Quality,
        threads: usize,
        quiet: usize,
        setup: impl Fn() + Clone + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let weights = Weights::read(path)?;
        let network = match device {
            Device::Cpu => Network::Cpu(Box::new(model::Network::new(&weights)?)),
            Device::Gpu(card) => {
                Network::Gpu(gpu::Network::new(card, &weights, quality.key_stride())?)
            }
        };
        let pool = |threads: usize| {
            let setup = setup.clone();
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads.max(1))
                .thread_name(|_| "separate".into())
                .start_handler(move |_| setup())
                .build()
                .map_err(|e| Error::Threads(e.to_string()))
        };
        Ok(Self {
            network,
            quality,
            signal: signal::Signal::new(),
            full: pool(threads)?,
            quiet: pool(quiet)?,
        })
    }

    /// Whether jobs of this quality can run on it.
    pub fn suits(&self, quality: Quality) -> bool {
        self.quality.key_stride() == quality.key_stride()
    }

    /// Run the network on one segment.
    fn run(
        &self,
        input: &[f32],
        quiet: bool,
        go_on: &mut (dyn FnMut() -> bool + Send),
    ) -> Result<buffer::Buffer, Error> {
        let pool = match quiet {
            true => &self.quiet,
            false => &self.full,
        };
        let mut go_on = || go_on();
        pool.install(|| {
            let prepared = self.signal.prepare(input);
            let levels = prepared.levels;
            let ((bands, time), by_frame) = match &self.network {
                Network::Cpu(network) => (
                    network.run(
                        prepared.bands,
                        prepared.time,
                        self.quality.key_stride(),
                        &mut go_on,
                    )?,
                    false,
                ),
                Network::Gpu(network) => (
                    network.run(&prepared.bands, &prepared.time, &mut go_on)?,
                    true,
                ),
            };
            Ok(self.signal.finish(&bands, by_frame, time, levels))
        })
    }
}
