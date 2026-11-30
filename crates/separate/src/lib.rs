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
/// Frames in a unit: 1.95 s, the pieces in which stems come out.
pub const UNIT: usize = SEGMENT / job::SEGMENT_UNITS;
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
        threads: usize,
        quiet: usize,
        setup: impl Fn() + Clone + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let weights = Weights::read(path)?;
        let network = match device {
            Device::Cpu => Network::Cpu(Box::new(model::Network::new(&weights)?)),
            Device::Gpu(card) => Network::Gpu(gpu::Network::new(card, &weights)?),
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
            signal: signal::Signal::new(),
            full: pool(threads)?,
            quiet: pool(quiet)?,
        })
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self.network, Network::Gpu(_))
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
                    network.run(prepared.bands, prepared.time, &mut go_on)?,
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
