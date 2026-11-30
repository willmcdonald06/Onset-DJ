// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Separating a track into stems: decode, separate piece by piece, and write its stems
//! file when all of it is done. Each piece can be played as soon as it is there
//! ([`StemJob::data`]). At the best quality the file is written after the first pass, and
//! again when the others have improved it.
//!
//! The track is decoded by the same code that decodes it onto a deck, so the stems line
//! up with it to the sample.
//!
//! Not RT-safe.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dj_engine::stem_codec::{BLOCK_FRAMES, EncodedStem, StemEncoder};
use dj_engine::{STEM_COUNT, StemData};
use dj_separate::{Assembler, CHANNELS, Job, Quality, SAMPLE_RATE, Segment, Separator};

use crate::decode::{LoadError, decode_stereo};
use crate::flac;
use crate::resample::{ResampleError, StereoResampler};
use crate::stems::{STEMS_FORMAT, STEMS_VERSION, quality_name, stems_path};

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

/// How far a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Going,
    /// The first pass is done, and the stems file written. There is more to do, to make
    /// it better.
    Playable,
    /// All done, and the stems file written.
    Done,
}

/// A track being separated.
pub struct StemJob {
    path: PathBuf,
    job: Job,
    engine_rate: u32,
    /// For the stems file, at the model's rate, and for decks, at the engine's.
    for_file: Vec<Assembler>,
    for_decks: Option<Assembler>,
    /// The file's units, encoded.
    encoded: Vec<Vec<u8>>,
    /// The first pass's units at the model's rate, if others are to improve them, and
    /// what the others have so far: the sum, and of how many.
    kept: HashMap<usize, [EncodedStem; STEM_COUNT]>,
    improved: HashMap<usize, (Vec<f32>, usize)>,
    written: bool,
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
        quality: Quality,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Self, SeparateError> {
        let job = Job::new(decode_stereo(path, SAMPLE_RATE, go_on)?, quality);
        let data = match unit_frames(quality, engine_rate) {
            Some(frames) => StemData::empty(frames as u64, job.units()),
            None => StemData::empty(1, 0),
        };
        Ok(Self {
            path: path.to_path_buf(),
            encoded: vec![Vec::new(); job.units()],
            job,
            engine_rate,
            for_file: Vec::new(),
            for_decks: None,
            kept: HashMap::new(),
            improved: HashMap::new(),
            written: false,
            data: Arc::new(data),
            last: None,
        })
    }

    /// The stems as they come, to play. `None` at engine rates that can't be done in
    /// pieces; then they can only be loaded from the file.
    pub fn data(&self) -> Option<Arc<StemData>> {
        unit_frames(self.job.quality(), self.engine_rate).map(|_| Arc::clone(&self.data))
    }

    pub fn quality(&self) -> Quality {
        self.job.quality()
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

    /// Whether all of it can be played, though it may still be improved.
    pub fn is_playable(&self) -> bool {
        self.job.is_playable()
    }

    /// Separate the piece most wanted by someone listening at `focus` (seconds). `go_on`
    /// and `quiet` are as for [`Job::step`].
    pub fn step(
        &mut self,
        separator: &Separator,
        focus: f64,
        quiet: bool,
        go_on: impl FnMut() -> bool + Send,
    ) -> Result<Progress, SeparateError> {
        let started = Instant::now();
        if let Some(segment) = self.job.step(separator, frame(focus), quiet, go_on)? {
            let took = started.elapsed();
            self.add(&segment)?;
            self.last = Some((segment, took));
        }
        if self.job.is_done() {
            self.write(self.job.quality())?;
            return Ok(Progress::Done);
        }
        if self.job.is_playable() && !self.written {
            self.write(Quality::Standard)?;
            self.written = true;
            return Ok(Progress::Playable);
        }
        Ok(Progress::Going)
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
        self.job.redo(other, last, quiet, &mut go_on)?;
        let started = Instant::now();
        let audio = self.job.redo(other, last, quiet, &mut go_on)?;
        Ok(Some(Comparison {
            first: &last.audio,
            first_took: *took,
            second: audio,
            second_took: started.elapsed(),
        }))
    }

    fn add(&mut self, segment: &Segment) -> Result<(), SeparateError> {
        let quality = self.job.quality();
        // First what may be waited for on a deck.
        if let (Some(frames), 0) = (unit_frames(quality, self.engine_rate), segment.pass) {
            if self.for_decks.is_none() {
                self.for_decks = self.job.assembler(0, frames, CHANNELS);
            }
            let audio = resample(&segment.audio, self.engine_rate)?;
            if let Some(assembler) = &mut self.for_decks {
                for (unit, audio) in assembler.add(segment.index, &audio) {
                    self.data.fill(unit, compress(&audio));
                }
            }
        }
        if self.for_file.is_empty() {
            self.for_file = (0..quality.passes())
                .filter_map(|pass| self.job.assembler(pass, quality.unit(), CHANNELS))
                .collect();
        }
        let Some(assembler) = self.for_file.get_mut(segment.pass) else {
            return Ok(());
        };
        let units = assembler.add(segment.index, &segment.audio);
        let mut finished = Vec::new();
        for (unit, audio) in units {
            match segment.pass {
                0 => {
                    if quality.passes() > 1 {
                        self.kept.insert(unit, compress(&audio));
                    }
                    finished.push((unit, audio));
                }
                _ => finished.extend(self.improve(unit, audio)),
            }
        }
        self.encode(finished);
        Ok(())
    }

    /// Take in a unit of a later pass. Once it's the last, the average of them all.
    fn improve(&mut self, unit: usize, audio: Vec<f32>) -> Option<(usize, Vec<f32>)> {
        let passes = self.job.quality().passes();
        let (mut sum, count) = match self.improved.remove(&unit) {
            Some((mut sum, count)) => {
                for (v, a) in sum.iter_mut().zip(&audio) {
                    *v += a;
                }
                (sum, count + 1)
            }
            None => (audio, 1),
        };
        if count + 1 < passes {
            self.improved.insert(unit, (sum, count));
            return None;
        }
        let first = expand(&self.kept.remove(&unit)?);
        for (v, a) in sum.iter_mut().zip(&first) {
            *v = (*v + a) / passes as f32;
        }
        Some((unit, sum))
    }

    /// Encode units for the file.
    fn encode(&mut self, units: Vec<(usize, Vec<f32>)>) {
        let frames = self.job.frames();
        let unit_frames = self.job.quality().unit();
        let encoded: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = units
                .into_iter()
                .map(|(unit, mut audio)| {
                    scope.spawn(move || {
                        lower_priority();
                        let first = unit * unit_frames;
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

    /// Write `<track>.stems.flac` next to the track.
    fn write(&self, quality: Quality) -> Result<(), SeparateError> {
        let target = stems_path(&self.path);
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(".tmp");
        let temporary = target.with_file_name(name);
        let comment = format!(
            "{STEMS_FORMAT}/{STEMS_VERSION} gain={GAIN:.6} stems=vocals,melody,bass,drums \
             model=htdemucs quality={}",
            quality_name(quality)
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
fn unit_frames(quality: Quality, rate: u32) -> Option<usize> {
    let frames = quality.unit() as u64 * u64::from(rate);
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

/// Undoes [`compress`].
fn expand(stems: &[EncodedStem; STEM_COUNT]) -> Vec<f32> {
    let frames = stems[0].frames() as usize;
    let mut out = vec![0.0; frames * CHANNELS];
    let mut block = vec![0.0; BLOCK_FRAMES * 2];
    for (stem, encoded) in stems.iter().enumerate() {
        for b in 0..encoded.blocks() {
            let count = encoded.block(b, &mut block);
            let to = out[b * BLOCK_FRAMES * CHANNELS..].chunks_exact_mut(CHANNELS);
            for (to, from) in to.zip(block.chunks_exact(2)).take(count) {
                to[stem * 2..stem * 2 + 2].copy_from_slice(from);
            }
        }
    }
    out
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
        for quality in Quality::ALL {
            let unit = quality.unit();
            assert_eq!(unit_frames(quality, 44_100), Some(unit));
            for rate in [48_000, 88_200, 96_000, 192_000, 32_000] {
                let frames = unit_frames(quality, rate).unwrap();
                let expected = unit as f64 * f64::from(rate) / f64::from(SAMPLE_RATE);
                assert_eq!(frames as f64, expected);
            }
            assert_eq!(unit_frames(quality, 44_101), None);
        }
    }

    #[test]
    fn later_passes_are_averaged_in() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/tone-44k1-stereo.flac");
        let mut job = StemJob::start(&path, 48_000, Quality::Best, &mut || true).unwrap();
        let unit: Vec<f32> = (0..CHANNELS * 3000)
            .map(|i| ((i / CHANNELS) as f32 * 0.01).sin() * 0.5)
            .collect();
        let close = |a: &[f32], b: &[f32]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
        };
        assert!(close(&expand(&compress(&unit)), &unit));
        job.kept.insert(7, compress(&unit));
        let twice: Vec<f32> = unit.iter().map(|v| v * 2.0).collect();
        let thrice: Vec<f32> = unit.iter().map(|v| v * 3.0).collect();
        assert!(job.improve(7, twice.clone()).is_none());
        let (number, average) = job.improve(7, thrice).unwrap();
        assert_eq!(number, 7);
        assert!(close(&average, &twice));
        assert!(job.kept.is_empty() && job.improved.is_empty());
    }

    /// Segments cut from one long sine, resampled apart and crossfaded, are the sine
    /// resampled in one go: no seams, no drift.
    #[test]
    fn pieces_resampled_apart_fit_together() {
        let rate = 48_000;
        let quality = Quality::Standard;
        let unit_44 = quality.unit();
        let segment_frames = unit_44 * 4;
        let total = unit_44 * 10;
        let wave = |n: usize, rate: u32, channel: usize| {
            let hz = 100.0 + 200.0 * channel as f64;
            (n as f64 * hz / f64::from(rate) * std::f64::consts::TAU).sin() as f32 * 0.5
        };
        let engine_unit = unit_frames(quality, rate).unwrap();
        // Segments 0..3 start at units 0, 3, 6 (and 9).
        let mut job = Job::new(vec![0.0; total * 2], quality);
        let mut assembler = job.test_assembler(0, engine_unit, CHANNELS);
        let mut out = vec![0.0f32; 10 * engine_unit * CHANNELS];
        for segment in [2, 0, 3, 1] {
            let start = segment * unit_44 * 3;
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
