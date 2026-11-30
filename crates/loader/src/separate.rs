// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Separating a track into stems: decode, separate piece by piece, and write its stems
//! file when all of it is done. Each piece can be played as soon as it is there
//! ([`StemJob::data`]).
//!
//! The track is decoded by the same code that decodes it onto a deck, so the stems line
//! up with it to the sample.
//!
//! Not RT-safe.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dj_engine::stem_codec::{EncodedStem, StemEncoder};
use dj_engine::{STEM_COUNT, StemData};
use dj_separate::{Assembler, CHANNELS, Job, SAMPLE_RATE, Segment, Separator, UNIT};

use crate::decode::{LoadError, decode_stereo};
use crate::flac;
use crate::resample::{ResampleError, StereoResampler};
use crate::stems::{STEMS_FORMAT, STEMS_VERSION, stems_path};

/// Stems are stored this many times quieter, because they can peak above full scale
/// where the mix doesn't. The file says so, and loading undoes it.
const GAIN: f32 = 2.0;

#[derive(Debug, thiserror::Error)]
pub enum SeparateError {
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error("{0}")]
    Separate(dj_separate::Error),
    #[error(transparent)]
    Resample(#[from] ResampleError),
    #[error("can't write the stems: {0}")]
    Write(std::io::Error),
    /// Told to stop.
    #[error("stopped")]
    Stopped,
}

impl From<dj_separate::Error> for SeparateError {
    fn from(error: dj_separate::Error) -> Self {
        match error {
            dj_separate::Error::Stopped => Self::Stopped,
            error => Self::Separate(error),
        }
    }
}

/// One piece from two separators.
pub struct Comparison<'a> {
    pub first: &'a [f32],
    pub first_took: Duration,
    pub second: Vec<f32>,
    pub second_took: Duration,
}

/// A track being separated.
pub struct StemJob {
    path: PathBuf,
    job: Job,
    engine_rate: u32,
    /// For the stems file, at the model's rate, and for decks, at the engine's.
    for_file: Option<Assembler>,
    for_decks: Option<Assembler>,
    /// The file's units, encoded.
    encoded: Vec<Vec<u8>>,
    data: Arc<StemData>,
    /// The last segment separated, and what doing so took.
    last: Option<(Segment, Duration)>,
}

impl StemJob {
    /// Decode `path`, to be separated for decks at `engine_rate`. `go_on` stops it by
    /// returning false.
    pub fn start(
        path: &Path,
        engine_rate: u32,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Self, SeparateError> {
        let job = Job::new(decode_stereo(path, SAMPLE_RATE, go_on)?);
        let data = match unit_frames(engine_rate) {
            Some(frames) => StemData::empty(frames as u64, job.units()),
            None => StemData::empty(1, 0),
        };
        Ok(Self {
            path: path.to_path_buf(),
            encoded: vec![Vec::new(); job.units()],
            job,
            engine_rate,
            for_file: None,
            for_decks: None,
            data: Arc::new(data),
            last: None,
        })
    }

    /// The stems as they come, to play. `None` at engine rates that can't be done in
    /// pieces; then they can only be loaded from the file.
    pub fn data(&self) -> Option<Arc<StemData>> {
        unit_frames(self.engine_rate).map(|_| Arc::clone(&self.data))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The part done, 0 to 1.
    pub fn progress(&self) -> f32 {
        self.job.progress()
    }

    /// Seconds from `focus` (seconds) on that are separated.
    pub fn lead(&self, focus: f64) -> f64 {
        match self.job.lead(frame(focus)) {
            usize::MAX => f64::INFINITY,
            frames => frames as f64 / f64::from(SAMPLE_RATE),
        }
    }

    /// Separate the piece most wanted by someone listening at `focus` (seconds). Returns
    /// whether that was the last, and the stems file is written. `go_on` and `quiet` are
    /// as for [`Job::step`].
    pub fn step(
        &mut self,
        separator: &Separator,
        focus: f64,
        quiet: bool,
        go_on: impl FnMut() -> bool + Send,
    ) -> Result<bool, SeparateError> {
        let started = Instant::now();
        if let Some(segment) = self.job.step(separator, frame(focus), quiet, go_on)? {
            let took = started.elapsed();
            self.add(&segment)?;
            self.last = Some((segment, took));
        }
        if !self.job.is_done() {
            return Ok(false);
        }
        self.write()?;
        Ok(true)
    }

    /// Do the last piece again with another separator: both results, and how long each
    /// took.
    pub fn compare(
        &self,
        other: &Separator,
        quiet: bool,
        mut go_on: impl FnMut() -> bool + Send,
    ) -> Result<Option<Comparison<'_>>, SeparateError> {
        let Some((last, took)) = &self.last else {
            return Ok(None);
        };
        // Once to get going (shaders are compiled, buffers made).
        self.job.redo(other, last.index, quiet, &mut go_on)?;
        let started = Instant::now();
        let audio = self.job.redo(other, last.index, quiet, &mut go_on)?;
        Ok(Some(Comparison {
            first: &last.audio,
            first_took: *took,
            second: audio,
            second_took: started.elapsed(),
        }))
    }

    fn add(&mut self, segment: &Segment) -> Result<(), SeparateError> {
        // First what may be waited for on a deck.
        if let Some(frames) = unit_frames(self.engine_rate) {
            if self.for_decks.is_none() {
                self.for_decks = self.job.assembler(frames, CHANNELS);
            }
            let audio = resample(&segment.audio, self.engine_rate)?;
            if let Some(assembler) = &mut self.for_decks {
                for (unit, audio) in assembler.add(segment.index, &audio) {
                    self.data.fill(unit, compress(&audio));
                }
            }
        }
        if self.for_file.is_none() {
            self.for_file = self.job.assembler(UNIT, CHANNELS);
        }
        if let Some(assembler) = &mut self.for_file {
            let frames = self.job.frames();
            let units = assembler.add(segment.index, &segment.audio);
            let encoded: Vec<_> = std::thread::scope(|scope| {
                let workers: Vec<_> = units
                    .into_iter()
                    .map(|(unit, mut audio)| {
                        scope.spawn(move || {
                            lower_priority();
                            let first = unit * UNIT;
                            audio.truncate((frames - first) * CHANNELS);
                            for v in &mut audio {
                                *v /= GAIN;
                            }
                            (unit, flac::encode(&audio, CHANNELS, first as u64))
                        })
                    })
                    .collect();
                workers.into_iter().filter_map(|w| w.join().ok()).collect()
            });
            for (unit, bytes) in encoded {
                self.encoded[unit] = bytes;
            }
        }
        Ok(())
    }

    /// Write `<track>.stems.flac` next to the track.
    fn write(&self) -> Result<(), SeparateError> {
        let target = stems_path(&self.path);
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(".tmp");
        let temporary = target.with_file_name(name);
        let comment = format!(
            "{STEMS_FORMAT}/{STEMS_VERSION} gain={GAIN:.6} stems=vocals,melody,bass,drums \
             model=htdemucs"
        );
        let frames = self.job.frames() as u64;
        let write = || {
            let mut file = std::fs::File::create(&temporary)?;
            file.write_all(&flac::header(SAMPLE_RATE, CHANNELS, frames, &comment))?;
            for unit in &self.encoded {
                file.write_all(unit)?;
            }
            drop(file);
            std::fs::rename(&temporary, &target)
        };
        write().map_err(|err| {
            let _ = std::fs::remove_file(&temporary);
            SeparateError::Write(err)
        })
    }
}

fn frame(seconds: f64) -> usize {
    (seconds.max(0.0) * f64::from(SAMPLE_RATE)) as usize
}

/// A unit's frames at `rate`, if that's a whole number.
fn unit_frames(rate: u32) -> Option<usize> {
    let frames = UNIT as u64 * u64::from(rate);
    let per_second = u64::from(SAMPLE_RATE);
    (rate > 0 && frames.is_multiple_of(per_second)).then_some((frames / per_second) as usize)
}

/// A segment at the engine's rate.
fn resample(audio: &[f32], rate: u32) -> Result<Vec<f32>, ResampleError> {
    if rate == SAMPLE_RATE {
        return Ok(audio.to_vec());
    }
    let mut pairs: [Vec<f32>; STEM_COUNT] = [const { Vec::new() }; STEM_COUNT];
    let side = |channel: usize| -> Vec<f32> {
        audio
            .iter()
            .skip(channel)
            .step_by(CHANNELS)
            .copied()
            .collect()
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = pairs
            .iter_mut()
            .enumerate()
            .map(|(stem, out)| {
                scope.spawn(move || {
                    lower_priority();
                    let mut resampler = StereoResampler::new(SAMPLE_RATE, rate)?;
                    let mut emit = |l: &[f32], r: &[f32]| {
                        out.extend(l.iter().zip(r).flat_map(|(l, r)| [*l, *r]));
                    };
                    resampler.push(&side(stem * 2), &side(stem * 2 + 1), &mut emit)?;
                    resampler.finish(&mut emit)
                })
            })
            .collect();
        workers.into_iter().try_for_each(|worker| {
            worker.join().unwrap_or_else(|_| {
                Err(ResampleError::Process("a resampler thread panicked".into()))
            })
        })
    })?;
    let frames = pairs[0].len() / 2;
    let mut out = vec![0.0; frames * CHANNELS];
    for (stem, pair) in pairs.iter().enumerate() {
        let frames = out.chunks_exact_mut(CHANNELS).zip(pair.chunks_exact(2));
        for (out, pair) in frames {
            out[stem * 2..stem * 2 + 2].copy_from_slice(pair);
        }
    }
    Ok(out)
}

/// Interleaved stems, encoded for playing.
fn compress(audio: &[f32]) -> [EncodedStem; STEM_COUNT] {
    let encode = |stem: usize| {
        let side = |channel: usize| -> Vec<f32> {
            audio
                .iter()
                .skip(stem * 2 + channel)
                .step_by(CHANNELS)
                .map(|v| v / GAIN)
                .collect()
        };
        let mut encoder = StemEncoder::new(GAIN);
        encoder.push(&side(0), &side(1));
        encoder.finish()
    };
    std::thread::scope(|scope| {
        let workers: [_; STEM_COUNT] = std::array::from_fn(|stem| {
            scope.spawn(move || {
                lower_priority();
                encode(stem)
            })
        });
        workers.map(|worker| match worker.join() {
            Ok(encoded) => encoded,
            Err(panic) => std::panic::resume_unwind(panic),
        })
    })
}

/// These threads come on top of the separator's and give way like them. (On Linux they
/// inherit that; elsewhere they don't.)
fn lower_priority() {
    dj_platform::lower_thread_priority(dj_platform::Priority::Lowest);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_whole_at_the_usual_rates() {
        assert_eq!(unit_frames(44_100), Some(UNIT));
        for rate in [48_000, 88_200, 96_000, 192_000, 32_000] {
            let frames = unit_frames(rate).unwrap();
            let expected = UNIT as f64 * f64::from(rate) / f64::from(SAMPLE_RATE);
            assert_eq!(frames as f64, expected);
        }
        assert_eq!(unit_frames(44_101), None);
    }

    /// Segments cut from one long sine, resampled apart and crossfaded, are the sine
    /// resampled in one go: no seams, no drift.
    #[test]
    fn pieces_resampled_apart_fit_together() {
        let rate = 48_000;
        let segment_frames = UNIT * 4;
        let total = UNIT * 10;
        let wave = |n: usize, rate: u32, channel: usize| {
            let hz = 100.0 + 200.0 * channel as f64;
            (n as f64 * hz / f64::from(rate) * std::f64::consts::TAU).sin() as f32 * 0.5
        };
        let engine_unit = unit_frames(rate).unwrap();
        // Segments 0..3 start at units 0, 3, 6 (and 9).
        let mut job = Job::new(vec![0.0; total * 2]);
        let mut assembler = job.test_assembler(0, engine_unit, CHANNELS);
        let mut out = vec![0.0f32; 10 * engine_unit * CHANNELS];
        for segment in [2, 0, 3, 1] {
            let start = segment * UNIT * 3;
            let audio: Vec<f32> = (0..segment_frames)
                .flat_map(|i| (0..CHANNELS).map(move |c| wave(start + i, SAMPLE_RATE, c)))
                .collect();
            let audio = resample(&audio, rate).unwrap();
            assert_eq!(audio.len(), engine_unit * 4 * CHANNELS);
            for (unit, piece) in assembler.add(segment, &audio) {
                let at = unit * engine_unit * CHANNELS;
                out[at..at + piece.len()].copy_from_slice(&piece);
            }
        }
        // All but the edges of the first segment, where the sine starts from nothing.
        let mut worst = 0.0f32;
        for n in 2000..out.len() / CHANNELS - 2000 {
            for c in 0..CHANNELS {
                worst = worst.max((out[n * CHANNELS + c] - wave(n, rate, c)).abs());
            }
        }
        assert!(worst < 0.003, "{worst}");
    }
}
