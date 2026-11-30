// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! A track being separated a segment at a time, in whatever order is wanted.
//!
//! The track is cut into *units*, a fraction of a segment. Segments overlap by a unit and
//! are crossfaded there, so units on an overlap need two segments, and the others one. At
//! standard quality:
//!
//! ```text
//! units      0  1  2  3  4  5  6  7
//! segment 0  ■  ■  ■  ◩
//! segment 1           ◩  ■  ■  ◩
//! ```
//!
//! Where the segments start is settled by the first place asked for, so that it falls
//! on a unit that one segment is enough for.
//!
//! At the best quality there are more passes over the track, with the segments starting
//! elsewhere, to be averaged with the first. The first is done before the others begin.

use std::collections::HashMap;

use crate::{CHANNELS, Error, ORDER, Quality, SEGMENT, Separator};

/// Where the segments of one pass lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    units: usize,
    /// Units in a segment, and from one to the next.
    length: usize,
    stride: usize,
    /// Segment `j` starts at unit `stride · j − shift`.
    shift: usize,
}

impl Grid {
    fn new(quality: Quality, units: usize, first: usize, pass: usize) -> Self {
        let length = quality.segment_units();
        let stride = length - 1;
        // The first unit of the track has no segment before it to wait for.
        let shift = match first {
            0 => 0,
            first => stride + 1 - first % stride,
        };
        Self {
            units,
            length,
            stride,
            shift: (shift + pass) % stride,
        }
    }

    fn segments(self) -> usize {
        (self.units + self.shift).div_ceil(self.stride)
    }

    /// The segments that cover a unit: one, or two that meet there.
    fn covering(self, unit: usize) -> impl Iterator<Item = usize> + Clone {
        let at = unit + self.shift;
        let segment = at / self.stride;
        let first = match at % self.stride {
            0 => segment.saturating_sub(1),
            _ => segment,
        };
        first..=segment
    }

    /// The units of the track that a segment covers, and where in the segment each is.
    fn units_of(self, segment: usize) -> impl Iterator<Item = (usize, usize)> {
        (0..self.length).filter_map(move |place| {
            let unit = (segment * self.stride + place).checked_sub(self.shift)?;
            (unit < self.units).then_some((unit, place))
        })
    }
}

/// One segment's stems: [`CHANNELS`] interleaved, silent outside the track.
pub struct Segment {
    pub pass: usize,
    pub index: usize,
    pub audio: Vec<f32>,
}

struct Pass {
    grid: Grid,
    done: Vec<bool>,
}

impl Pass {
    fn unit_done(&self, unit: usize) -> bool {
        self.grid.covering(unit).all(|s| self.done[s])
    }

    fn is_done(&self) -> bool {
        self.done.iter().all(|d| *d)
    }

    fn count(&self) -> usize {
        self.done.iter().filter(|d| **d).count()
    }
}

pub struct Job {
    track: Vec<f32>,
    quality: Quality,
    units: usize,
    /// Empty until the first segment is asked for.
    passes: Vec<Pass>,
}

impl Job {
    /// `track`: interleaved stereo at [`crate::SAMPLE_RATE`].
    pub fn new(track: Vec<f32>, quality: Quality) -> Self {
        Self {
            units: (track.len() / 2).div_ceil(quality.unit()),
            track,
            quality,
            passes: Vec::new(),
        }
    }

    pub fn quality(&self) -> Quality {
        self.quality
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
        let total: usize = self.passes.iter().map(|p| p.done.len()).sum();
        let done: usize = self.passes.iter().map(Pass::count).sum();
        match total {
            0 => 0.0,
            total => done as f32 / total as f32,
        }
    }

    pub fn is_done(&self) -> bool {
        self.units == 0 || (!self.passes.is_empty() && self.passes.iter().all(Pass::is_done))
    }

    /// Whether the first pass is done: the whole track can be played.
    pub fn is_playable(&self) -> bool {
        self.units == 0 || self.passes.first().is_some_and(Pass::is_done)
    }

    /// Frames from `focus` on that can be played.
    pub fn lead(&self, focus: usize) -> usize {
        let unit_frames = self.quality.unit();
        let Some(pass) = self.passes.first() else {
            return 0;
        };
        match (focus / unit_frames..self.units).find(|u| !pass.unit_done(*u)) {
            Some(unit) => (unit * unit_frames).saturating_sub(focus),
            None => usize::MAX,
        }
    }

    /// The segment to do next for a listener at frame `focus`, and its pass: in the first
    /// pass, the first missing from there on, else the first missing; then those of the
    /// other passes, side by side. Settles where the segments start.
    fn next(&mut self, focus: usize) -> Option<(usize, usize)> {
        let first = (focus / self.quality.unit()).min(self.units.checked_sub(1)?);
        if self.passes.is_empty() {
            self.passes = (0..self.quality.passes())
                .map(|pass| {
                    let grid = Grid::new(self.quality, self.units, first, pass);
                    Pass {
                        grid,
                        done: vec![false; grid.segments()],
                    }
                })
                .collect();
        }
        let pass = self.passes.first()?;
        let unit = (first..self.units)
            .chain(0..first)
            .find(|u| !pass.unit_done(*u));
        if let Some(unit) = unit {
            let segment = pass.grid.covering(unit).find(|s| !pass.done[*s])?;
            return Some((0, segment));
        }
        let (number, pass) = self
            .passes
            .iter()
            .enumerate()
            .filter(|(_, pass)| !pass.is_done())
            .min_by_key(|(_, pass)| pass.count())?;
        Some((number, pass.done.iter().position(|d| !d)?))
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
        let Some((pass, index)) = self.next(focus) else {
            return Ok(None);
        };
        let grid = self.passes[pass].grid;
        let audio = self.separate(separator, grid, index, quiet, &mut go_on)?;
        self.passes[pass].done[index] = true;
        Ok(Some(Segment { pass, index, audio }))
    }

    /// Separate a segment that is done again (to compare devices).
    pub fn redo(
        &self,
        separator: &Separator,
        segment: &Segment,
        quiet: bool,
        mut go_on: impl FnMut() -> bool + Send,
    ) -> Result<Vec<f32>, Error> {
        match self.passes.get(segment.pass) {
            Some(pass) => self.separate(separator, pass.grid, segment.index, quiet, &mut go_on),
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
        let begins = (index * grid.stride) as isize - grid.shift as isize;
        let unit = self.quality.unit();
        let skipped = begins.min(0).unsigned_abs() * unit;
        let start = begins.max(0) as usize * unit;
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
        let first = focus / self.quality.unit();
        let grid = Grid::new(self.quality, self.units, first, 0);
        Assembler::new(grid, unit_frames, channels)
    }

    /// Puts one pass's segments together. Call once the first segment is done.
    pub fn assembler(&self, pass: usize, unit_frames: usize, channels: usize) -> Option<Assembler> {
        let grid = self.passes.get(pass)?.grid;
        Some(Assembler::new(grid, unit_frames, channels))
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
    fn new(grid: Grid, unit_frames: usize, channels: usize) -> Self {
        Self {
            grid,
            unit_frames,
            channels,
            waiting: HashMap::new(),
        }
    }

    /// Take in a segment of interleaved audio and give out the units it finishes.
    pub fn add(&mut self, segment: usize, audio: &[f32]) -> Vec<(usize, Vec<f32>)> {
        let size = self.unit_frames * self.channels;
        let mut finished = Vec::new();
        for (unit, place) in self.grid.units_of(segment) {
            let mut own = audio[place * size..(place + 1) * size].to_vec();
            if self.grid.covering(unit).count() == 1 {
                finished.push((unit, own));
                continue;
            }
            let n = self.unit_frames as f32;
            for (i, frame) in own.chunks_exact_mut(self.channels).enumerate() {
                let up = (i as f32 + 0.5) / n;
                let gain = match place {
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

    const ALL: [Quality; 3] = [Quality::Fast, Quality::Standard, Quality::Best];

    #[test]
    fn the_first_unit_wanted_needs_one_segment() {
        for quality in ALL {
            for units in 1..30 {
                for first in 0..units {
                    let grid = Grid::new(quality, units, first, 0);
                    assert_eq!(grid.covering(first).count(), 1, "{first} of {units}");
                    if first > 0 && first + 1 < units {
                        assert_eq!(grid.covering(first + 1).count(), 1);
                    }
                    for pass in 0..quality.passes() {
                        check(Grid::new(quality, units, first, pass));
                    }
                }
            }
        }
    }

    /// Both ways round agree, and everything is covered.
    fn check(grid: Grid) {
        let mut covered = vec![Vec::new(); grid.units];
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

    #[test]
    fn passes_put_their_seams_elsewhere() {
        let quality = Quality::Best;
        let shifts: Vec<usize> = (0..quality.passes())
            .map(|pass| Grid::new(quality, 50, 20, pass).shift)
            .collect();
        for (i, shift) in shifts.iter().enumerate() {
            assert!(!shifts[..i].contains(shift), "{shifts:?}");
        }
    }

    /// Do a job without the network, in the order it asks for. Returns the passes of its
    /// segments, and the first pass's units, in order.
    fn order(quality: Quality, frames: usize, focus: &[usize]) -> (Vec<usize>, Vec<usize>) {
        let mut job = Job::new(vec![0.0; frames * 2], quality);
        let mut assemblers: Vec<Assembler> = Vec::new();
        let (mut passes, mut units) = (Vec::new(), vec![Vec::new(); quality.passes()]);
        let mut wanted = focus.iter();
        let mut at = 0;
        loop {
            at = wanted.next().copied().unwrap_or(at);
            let Some((pass, segment)) = job.next(at) else {
                break;
            };
            assert!(pass == 0 || job.is_playable());
            job.passes[pass].done[segment] = true;
            passes.push(pass);
            if assemblers.is_empty() {
                assemblers = (0..quality.passes())
                    .map(|pass| job.assembler(pass, 2, 1).unwrap())
                    .collect();
            }
            let audio = vec![1.0; quality.segment_units() * 2];
            for (unit, audio) in assemblers[pass].add(segment, &audio) {
                // Crossfades add up to one.
                assert!(audio.iter().all(|v| (v - 1.0).abs() < 1e-6));
                assert!(job.passes[pass].unit_done(unit));
                units[pass].push(unit);
            }
        }
        assert!(job.is_done() && job.progress() == 1.0);
        for units in &units {
            let mut sorted = units.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (0..job.units()).collect::<Vec<_>>());
        }
        (passes, units.swap_remove(0))
    }

    #[test]
    fn starts_where_the_listener_is_and_does_everything_once() {
        for quality in ALL {
            let unit = quality.unit();
            // 40 units, listening to unit 5.
            let (_, units) = order(quality, unit * 40, &[unit * 5 + 10]);
            assert_eq!(&units[..2], [5, 6]);
            // Jumping about.
            order(quality, unit * 40 - 7, &[unit * 5, unit * 9, 0, unit * 99]);
            // Very short, and empty.
            assert_eq!(order(quality, 5, &[0]).1, [0]);
            assert_eq!(order(quality, 5, &[9999]).1, [0]);
            let mut empty = Job::new(Vec::new(), quality);
            assert!(empty.is_done() && empty.next(0).is_none());
        }
    }

    #[test]
    fn the_first_pass_comes_first_and_the_others_side_by_side() {
        let (passes, _) = order(Quality::Best, Quality::Best.unit() * 30, &[0]);
        let first = passes.iter().take_while(|p| **p == 0).count();
        assert!(!passes[first..].contains(&0));
        assert_eq!(passes[first..first + 4], [1, 2, 1, 2]);
    }

    #[test]
    fn lead_counts_from_the_listener() {
        let unit = Quality::Standard.unit();
        let mut job = Job::new(vec![0.0; unit * 12 * 2], Quality::Standard);
        assert_eq!(job.lead(unit * 5 + 10), 0);
        let (pass, segment) = job.next(unit * 5 + 10).unwrap();
        job.passes[pass].done[segment] = true;
        assert_eq!(job.lead(unit * 5 + 10), unit * 2 - 10);
        assert_eq!(job.lead(0), 0);
        job.passes[0].done.fill(true);
        assert_eq!(job.lead(0), usize::MAX);
    }
}
