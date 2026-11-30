// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! A track being separated a segment at a time, in whatever order is wanted.
//!
//! The track is cut into *units* of a quarter segment. A segment covers four units, and
//! the next starts three on, so that every third unit is covered by two segments, which
//! are crossfaded there. Those need both segments; the others are done with one.
//!
//! ```text
//! units      0  1  2  3  4  5  6  7
//! segment 0  ■  ■  ■  ◩
//! segment 1           ◩  ■  ■  ◩
//! ```
//!
//! Where the segments start is settled by the first place asked for, so that it falls
//! on a unit that one segment is enough for.

use std::collections::HashMap;

use crate::{CHANNELS, Error, ORDER, SEGMENT, Separator, UNIT};

/// Units in a segment.
pub(crate) const SEGMENT_UNITS: usize = 4;
/// Units from one segment to the next.
const STRIDE_UNITS: usize = 3;

/// Where the segments lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    units: usize,
    /// Segment `j` starts at unit `3j − shift`.
    shift: usize,
}

impl Grid {
    fn new(units: usize, first: usize) -> Self {
        // The first unit of the track has no segment before it to wait for.
        let shift = match first {
            0 => 0,
            first => (STRIDE_UNITS + 1 - first % STRIDE_UNITS) % STRIDE_UNITS,
        };
        Self { units, shift }
    }

    fn segments(self) -> usize {
        (self.units + self.shift).div_ceil(STRIDE_UNITS)
    }

    /// The segments that cover a unit: one, or two that meet there.
    fn covering(self, unit: usize) -> impl Iterator<Item = usize> + Clone {
        let at = unit + self.shift;
        let segment = at / STRIDE_UNITS;
        let first = match at % STRIDE_UNITS {
            0 => segment.saturating_sub(1),
            _ => segment,
        };
        first..=segment
    }

    /// The units of the track that a segment covers, and which quarter each is.
    fn units_of(self, segment: usize) -> impl Iterator<Item = (usize, usize)> {
        (0..SEGMENT_UNITS).filter_map(move |quarter| {
            let unit = (segment * STRIDE_UNITS + quarter).checked_sub(self.shift)?;
            (unit < self.units).then_some((unit, quarter))
        })
    }
}

/// One segment's stems: [`CHANNELS`] interleaved, four units long, silent outside the
/// track.
pub struct Segment {
    pub index: usize,
    pub audio: Vec<f32>,
}

pub struct Job {
    track: Vec<f32>,
    units: usize,
    grid: Option<Grid>,
    done: Vec<bool>,
}

impl Job {
    /// `track`: interleaved stereo at [`crate::SAMPLE_RATE`].
    pub fn new(track: Vec<f32>) -> Self {
        Self {
            units: (track.len() / 2).div_ceil(UNIT),
            track,
            grid: None,
            done: Vec::new(),
        }
    }

    /// Frames in the track.
    pub fn frames(&self) -> usize {
        self.track.len() / 2
    }

    pub fn units(&self) -> usize {
        self.units
    }

    /// The part done, 0 to 1.
    pub fn progress(&self) -> f32 {
        match self.done.len() {
            0 => 0.0,
            n => self.done.iter().filter(|d| **d).count() as f32 / n as f32,
        }
    }

    pub fn is_done(&self) -> bool {
        self.units == 0 || (!self.done.is_empty() && self.done.iter().all(|d| *d))
    }

    fn unit_done(&self, unit: usize) -> bool {
        self.grid
            .is_some_and(|grid| grid.covering(unit).all(|s| self.done[s]))
    }

    /// Frames from `focus` on that are separated.
    pub fn lead(&self, focus: usize) -> usize {
        let first = focus / UNIT;
        match (first..self.units).find(|u| !self.unit_done(*u)) {
            Some(unit) => (unit * UNIT).saturating_sub(focus),
            None => usize::MAX,
        }
    }

    /// The segment to do next for a listener at frame `focus`: the first missing from
    /// there on, else the first missing. Settles where the segments start.
    fn next(&mut self, focus: usize) -> Option<(Grid, usize)> {
        let first = (focus / UNIT).min(self.units.checked_sub(1)?);
        let grid = *self
            .grid
            .get_or_insert_with(|| Grid::new(self.units, first));
        if self.done.is_empty() {
            self.done = vec![false; grid.segments()];
        }
        let unit = (first..self.units)
            .chain(0..first)
            .find(|u| !self.unit_done(*u))?;
        let segment = grid.covering(unit).find(|s| !self.done[*s])?;
        Some((grid, segment))
    }

    /// Separate the segment most wanted by a listener at frame `focus`. `None` if
    /// everything is done. `go_on` is asked often; it may block to pause, and stops by
    /// returning false, which leaves the segment undone. `quiet`: use fewer threads.
    pub fn step(
        &mut self,
        separator: &Separator,
        focus: usize,
        quiet: bool,
        mut go_on: impl FnMut() -> bool + Send,
    ) -> Result<Option<Segment>, Error> {
        let Some((grid, index)) = self.next(focus) else {
            return Ok(None);
        };
        let audio = self.separate(separator, grid, index, quiet, &mut go_on)?;
        self.done[index] = true;
        Ok(Some(Segment { index, audio }))
    }

    /// Separate a segment that is done again (to compare devices).
    pub fn redo(
        &self,
        separator: &Separator,
        index: usize,
        quiet: bool,
        mut go_on: impl FnMut() -> bool + Send,
    ) -> Result<Vec<f32>, Error> {
        match self.grid {
            Some(grid) => self.separate(separator, grid, index, quiet, &mut go_on),
            None => Ok(Vec::new()),
        }
    }

    fn separate(
        &self,
        separator: &Separator,
        grid: Grid,
        index: usize,
        quiet: bool,
        go_on: &mut (dyn FnMut() -> bool + Send),
    ) -> Result<Vec<f32>, Error> {
        // The part of the segment that is in the track.
        let begins = (index * STRIDE_UNITS) as isize - grid.shift as isize;
        let skipped = begins.min(0).unsigned_abs() * UNIT;
        let start = begins.max(0) as usize * UNIT;
        let length = (SEGMENT - skipped).min(self.frames() - start);
        let (input, lead) = padded(&self.track, start, length);
        let output = separator.run(&input, quiet, go_on)?;
        let mut audio = vec![0.0; SEGMENT * CHANNELS];
        for i in 0..length {
            let from = &output[(lead + i) * CHANNELS..][..CHANNELS];
            let to = &mut audio[(skipped + i) * CHANNELS..][..CHANNELS];
            for (stem, model) in ORDER.iter().enumerate() {
                to[stem * 2..stem * 2 + 2].copy_from_slice(&from[model * 2..model * 2 + 2]);
            }
        }
        Ok(audio)
    }

    /// An assembler for a job that starts at frame `focus`, without separating anything
    /// (for tests).
    #[doc(hidden)]
    pub fn test_assembler(
        &mut self,
        focus: usize,
        unit_frames: usize,
        channels: usize,
    ) -> Assembler {
        let _ = self.next(focus);
        let grid = self.grid.unwrap_or(Grid::new(self.units, 0));
        Assembler {
            grid,
            unit_frames,
            channels,
            waiting: HashMap::new(),
        }
    }

    /// Puts this job's segments together. Call once its first segment is done.
    pub fn assembler(&self, unit_frames: usize, channels: usize) -> Option<Assembler> {
        Some(Assembler {
            grid: self.grid?,
            unit_frames,
            channels,
            waiting: HashMap::new(),
        })
    }
}

/// Crossfades segments into finished units, at any sample rate that keeps a unit a whole
/// number of frames.
pub struct Assembler {
    grid: Grid,
    unit_frames: usize,
    channels: usize,
    /// Units with one of their two segments, already faded.
    waiting: HashMap<usize, Vec<f32>>,
}

impl Assembler {
    /// Take in a segment (`audio`: four units of interleaved audio) and give out the
    /// units it finishes.
    pub fn add(&mut self, segment: usize, audio: &[f32]) -> Vec<(usize, Vec<f32>)> {
        let size = self.unit_frames * self.channels;
        let mut finished = Vec::new();
        for (unit, quarter) in self.grid.units_of(segment) {
            let mut own = audio[quarter * size..(quarter + 1) * size].to_vec();
            if self.grid.covering(unit).count() == 1 {
                finished.push((unit, own));
                continue;
            }
            let n = self.unit_frames as f32;
            for (i, frame) in own.chunks_exact_mut(self.channels).enumerate() {
                let up = (i as f32 + 0.5) / n;
                let gain = match quarter {
                    0 => up,
                    _ => 1.0 - up,
                };
                for v in frame {
                    *v *= gain;
                }
            }
            match self.waiting.remove(&unit) {
                Some(other) => {
                    for (v, o) in own.iter_mut().zip(&other) {
                        *v += o;
                    }
                    finished.push((unit, own));
                }
                None => {
                    self.waiting.insert(unit, own);
                }
            }
        }
        finished
    }
}

/// A full segment holding the `length` frames at `start` in the middle, with whatever
/// of the track is around them, and how far in they are.
fn padded(track: &[f32], start: usize, length: usize) -> (Vec<f32>, usize) {
    let lead = (SEGMENT - length) / 2;
    let frames = track.len() / 2;
    let from = start.saturating_sub(lead);
    let to = (start + SEGMENT - lead).min(frames);
    // Where `from` lands in the segment.
    let at = lead - (start - from);
    let mut out = vec![0.0; SEGMENT * 2];
    out[at * 2..(at + to - from) * 2].copy_from_slice(&track[from * 2..to * 2]);
    (out, lead)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_centres_the_end_of_a_track() {
        let track: Vec<f32> = (0..SEGMENT * 4).map(|i| i as f32).collect();
        let (whole, lead) = padded(&track, 0, SEGMENT);
        assert_eq!((lead, whole.len()), (0, SEGMENT * 2));
        assert_eq!(whole, track[..SEGMENT * 2]);
        // 1000 frames left: the rest of the segment is what came before them, and
        // silence.
        let start = SEGMENT * 2 - 1000;
        let (end, lead) = padded(&track, start, 1000);
        assert_eq!(end[lead * 2], (start * 2) as f32);
        assert_eq!(end[0], ((start - lead) * 2) as f32);
        assert_eq!(end[(lead + 1000) * 2..].iter().sum::<f32>(), 0.0);
        // A track shorter than a segment.
        let (short, lead) = padded(&track[..20], 0, 10);
        assert_eq!(short[lead * 2 + 5], 5.0);
        assert_eq!(short[..lead * 2].iter().sum::<f32>(), 0.0);
    }

    #[test]
    fn the_first_unit_wanted_needs_one_segment() {
        for units in 1..20 {
            for first in 0..units {
                let grid = Grid::new(units, first);
                assert_eq!(grid.covering(first).count(), 1, "{first} of {units}");
                if first > 0 && first + 1 < units {
                    assert_eq!(grid.covering(first + 1).count(), 1);
                }
                // Both ways round agree, and everything is covered.
                let mut covered = vec![Vec::new(); units];
                for segment in 0..grid.segments() {
                    let mut any = false;
                    for (unit, _) in grid.units_of(segment) {
                        covered[unit].push(segment);
                        any = true;
                    }
                    assert!(any, "segment {segment} of {grid:?} is empty");
                }
                for (unit, segments) in covered.iter().enumerate() {
                    assert_eq!(*segments, grid.covering(unit).collect::<Vec<_>>());
                }
            }
        }
    }

    /// Do a job without the network, in the order it asks for.
    fn order(frames: usize, focus: &[usize]) -> (Vec<usize>, Vec<usize>) {
        let mut job = Job::new(vec![0.0; frames * 2]);
        let mut assembler = None;
        let (mut segments, mut units) = (Vec::new(), Vec::new());
        let mut wanted = focus.iter();
        let mut at = 0;
        loop {
            at = wanted.next().copied().unwrap_or(at);
            let Some((_, segment)) = job.next(at) else {
                break;
            };
            job.done[segment] = true;
            segments.push(segment);
            let assembler = assembler.get_or_insert_with(|| job.assembler(2, 1).unwrap());
            let finished = assembler.add(segment, &[1.0; 8]);
            for (unit, audio) in finished {
                // Crossfades add up to one.
                assert!(audio.iter().all(|v| (v - 1.0).abs() < 1e-6));
                assert!(job.unit_done(unit));
                units.push(unit);
            }
        }
        assert!(job.is_done() && job.progress() == 1.0);
        (segments, units)
    }

    #[test]
    fn starts_where_the_listener_is_and_does_everything_once() {
        // 12 units, listening to unit 5.
        let (segments, units) = order(UNIT * 12, &[UNIT * 5 + 10]);
        assert_eq!(&units[..2], [5, 6]);
        assert_eq!(segments.len(), Grid::new(12, 5).segments());
        let mut sorted = units.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..12).collect::<Vec<_>>());
        // Jumping about.
        let (_, units) = order(UNIT * 12 - 7, &[UNIT * 5, UNIT * 9, 0, UNIT * 99]);
        assert_eq!(units.len(), 12);
        // Very short, and empty.
        assert_eq!(order(5, &[0]).1, [0]);
        assert_eq!(order(5, &[9999]).1, [0]);
        let mut empty = Job::new(Vec::new());
        assert!(empty.is_done() && empty.next(0).is_none());
    }

    #[test]
    fn lead_counts_from_the_listener() {
        let mut job = Job::new(vec![0.0; UNIT * 12 * 2]);
        assert_eq!(job.lead(UNIT * 5 + 10), 0);
        let (_, segment) = job.next(UNIT * 5 + 10).unwrap();
        job.done[segment] = true;
        assert_eq!(job.lead(UNIT * 5 + 10), UNIT * 2 - 10);
        assert_eq!(job.lead(0), 0);
        job.done.fill(true);
        assert_eq!(job.lead(0), usize::MAX);
    }
}
