// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Phrase analysis: a track split into phrases on its bar lines, each labelled as the
//! part of the song it is (intro, groove, buildup, drop, break, outro).
//!
//! It works from what the analysis already has, so it is cheap enough to redo in the
//! UI whenever the beatgrid changes:
//!
//! 1. Each bar gets its loudness (mean band peaks over the bar, from the waveform
//!    summary), its bass and highs, and how many of its beats have a kick.
//! 2. Phrases are [`BLOCK_BARS`] long. They start on the bar (of eight) where the
//!    sound changes most from the bars before to the bars after, summed over the
//!    track; bar 1 of the grid wins near ties, since that is what the bar numbers
//!    count from.
//! 3. Each block is high energy (kicks, and nearly as loud as the loudest part),
//!    sparse (few kicks) or in between, relative to the track itself.
//! 4. The blocks are named from that sequence: what comes before the first high block
//!    is the intro and after the last the outro; sparse blocks between are breaks; a
//!    high block after a break is a drop, otherwise a groove; the block leading into
//!    a drop is a buildup when it rises (or has drums back).
//! 5. Neighbouring blocks with the same name join: a 32-bar intro is one phrase.
//!    Silence before the music is left out: the intro starts with the sound.
//!
//! Made for music with steady bars (most dance music); anything else still gets a
//! split, just less meaningful names.
//!
//! Not RT-safe.

use dj_engine::BeatGrid;

use crate::TrackAnalysis;
use crate::waveform::{HIGH, LOW, MID, PEAK};

/// Bars in a block: the unit phrases are made of.
pub const BLOCK_BARS: usize = 8;
/// Beats in a bar (the grid's bar lines are every fourth beat).
const BEATS_PER_BAR: f64 = 4.0;
/// Bars quieter than this (mean band level, 0..1) before the music are silence.
const SILENT: f32 = 0.02;
/// Fewer bars than this get no phrases (a sample or a loop, not a song).
const MIN_BARS: usize = 16;
/// Blocks needing kicks on at least this share of beats to count as drums.
const DRUMS: f32 = 0.45;
/// Bass this strong (relative to the track) counts as drums too.
const DRUM_BASS: f32 = 0.6;
/// High energy: this loud, with this much bass, relative to the loud end of the track.
const HIGH_LOUDNESS: f32 = 0.86;
const HIGH_BASS: f32 = 0.75;
/// A block leading into a drop is a buildup when its second half is this much louder
/// than its first (or its highs rise this much).
const BUILDUP_RISE: f32 = 1.12;
/// Phrase starts that score within this share of the best use bar 1's.
const BAR_ONE_PREFERENCE: f32 = 0.9;

/// What part of the song a phrase is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Intro,
    Groove,
    Buildup,
    Drop,
    Break,
    Outro,
}

impl Section {
    pub const ALL: [Section; 6] = [
        Section::Intro,
        Section::Groove,
        Section::Buildup,
        Section::Drop,
        Section::Break,
        Section::Outro,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Section::Intro => "Intro",
            Section::Groove => "Groove",
            Section::Buildup => "Buildup",
            Section::Drop => "Drop",
            Section::Break => "Break",
            Section::Outro => "Outro",
        }
    }
}

/// One phrase: `bars` bars of `bar` frames, from `start` to `end` (frames). The first
/// starts at the start of the track, taking in any part bar before the first bar
/// line; the last ends at or after the end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phrase {
    pub start: f64,
    pub end: f64,
    pub bars: u32,
    /// Frames per bar.
    pub bar: f64,
    pub section: Section,
}

impl Phrase {
    pub fn contains(&self, frame: f64) -> bool {
        (self.start..self.end).contains(&frame)
    }

    /// Which of its bars `frame` is in, from 1 (counted back from its end, so a
    /// part bar at the start of the track counts with the first whole one).
    pub fn bar_at(&self, frame: f64) -> u32 {
        let left = ((self.end - frame) / self.bar).ceil().max(1.0) as u32;
        (self.bars + 1).saturating_sub(left).max(1)
    }
}

/// The phrase playing at `frame`, and the one after it.
pub fn at(phrases: &[Phrase], frame: f64) -> Option<(usize, &Phrase)> {
    let i = phrases.partition_point(|p| p.end <= frame);
    phrases.get(i).filter(|p| p.contains(frame)).map(|p| (i, p))
}

/// What one bar sounds like.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BarFeatures {
    /// Mean of the band peaks, 0..1.
    pub loudness: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    /// Share of the bar's beats with a kick on them.
    pub kicks: f32,
}

impl BarFeatures {
    fn distance(&self, other: &BarFeatures) -> f32 {
        (self.loudness - other.loudness).abs()
            + (self.low - other.low).abs()
            + (self.mid - other.mid).abs()
            + (self.high - other.high).abs()
            + 0.5 * (self.kicks - other.kicks).abs()
    }

    fn mean(bars: &[BarFeatures]) -> BarFeatures {
        let n = bars.len().max(1) as f32;
        let sum = bars
            .iter()
            .fold(BarFeatures::default(), |a, b| BarFeatures {
                loudness: a.loudness + b.loudness,
                low: a.low + b.low,
                mid: a.mid + b.mid,
                high: a.high + b.high,
                kicks: a.kicks + b.kicks,
            });
        BarFeatures {
            loudness: sum.loudness / n,
            low: sum.low / n,
            mid: sum.mid / n,
            high: sum.high / n,
            kicks: sum.kicks / n,
        }
    }
}

/// The bars of a track on `grid`: the frame of the first bar line (the one nearest
/// the start of the track) and each bar's features.
pub fn bars(analysis: &TrackAnalysis, grid: &BeatGrid) -> (f64, Vec<BarFeatures>) {
    let bar = grid.period * BEATS_PER_BAR;
    if !(bar.is_finite() && bar > 0.0) {
        return (0.0, Vec::new());
    }
    let first_bar = (grid.beat_at(0.0) / BEATS_PER_BAR).round();
    let first = grid.frame_of(first_bar * BEATS_PER_BAR);
    let count = ((analysis.frames as f64 - first) / bar).ceil().max(0.0) as usize;
    let wave = &analysis.waveform;
    let Some(bins) = wave.levels.first() else {
        return (first, Vec::new());
    };
    let per_bin = f64::from(wave.frames_per_bin.max(1));
    let features = (0..count)
        .map(|i| {
            let from = first + i as f64 * bar;
            let to = from + bar;
            let (a, b) = (
                (from.max(0.0) / per_bin) as usize,
                ((to / per_bin) as usize).min(bins.len()),
            );
            let slice = bins.get(a..b.max(a)).unwrap_or_default();
            let n = slice.len().max(1) as f32;
            let mean =
                |band: usize| slice.iter().map(|b| f32::from(b[band])).sum::<f32>() / n / 255.0;
            let (low, mid, high) = (mean(LOW), mean(MID), mean(HIGH));
            // Beats with a kick within a sixth of a beat of them.
            let reach = grid.period / 6.0;
            let kicked = (0..BEATS_PER_BAR as usize)
                .filter(|&beat| {
                    let at = from + beat as f64 * grid.period;
                    !analysis.kicks_between(at - reach, at + reach).is_empty()
                })
                .count();
            BarFeatures {
                loudness: (low + mid + high + mean(PEAK)) / 4.0,
                low,
                mid,
                high,
                kicks: kicked as f32 / BEATS_PER_BAR as f32,
            }
        })
        .collect();
    (first, features)
}

/// Split `analysis`'s track into phrases on `grid` (whose anchor is a downbeat).
/// Empty for very short tracks.
pub fn phrases(analysis: &TrackAnalysis, grid: &BeatGrid) -> Vec<Phrase> {
    let (first, bars) = bars(analysis, grid);
    // Silence before the music is no part of it: the intro starts on the bar the
    // sound does.
    let lead = bars.iter().position(|b| b.loudness >= SILENT).unwrap_or(0);
    let first = first + lead as f64 * grid.period * BEATS_PER_BAR;
    let bars = &bars[lead..];
    if bars.len() < MIN_BARS {
        return Vec::new();
    }
    // The bar index (from `first`) that is bar 1 of the grid's numbering.
    let bar_one = (-(grid.beat_at(first) / BEATS_PER_BAR).round() as i64)
        .rem_euclid(BLOCK_BARS as i64) as usize;
    let offset = phrase_offset(bars, bar_one);
    // Blocks: a short one first if the phrases don't start at bar 0.
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    let mut next = match offset {
        0 => BLOCK_BARS,
        o => o,
    };
    while start < bars.len() {
        let end = next.min(bars.len());
        blocks.push((start, end));
        start = end;
        next = end + BLOCK_BARS;
    }
    // A leftover bar or two at either end joins its neighbour.
    if blocks.len() > 1 && blocks[0].1 - blocks[0].0 < BLOCK_BARS / 2 {
        let (s, _) = blocks.remove(0);
        blocks[0].0 = s;
    }
    if blocks.len() > 1 && blocks[blocks.len() - 1].1 - blocks[blocks.len() - 1].0 < 2 {
        let (_, e) = blocks.pop().unwrap_or_default();
        if let Some(last) = blocks.last_mut() {
            last.1 = e;
        }
    }
    let features: Vec<BlockFeatures> = blocks
        .iter()
        .map(|&(s, e)| BlockFeatures::of(&bars[s..e]))
        .collect();
    let sections = name_blocks(&features);
    let bar = grid.period * BEATS_PER_BAR;
    let frame = |bar_index: usize| first + bar_index as f64 * bar;

    // Join neighbours with the same name: a 32-bar intro is one phrase.
    let mut phrases: Vec<Phrase> = Vec::new();
    for (&(s, e), section) in blocks.iter().zip(sections) {
        match phrases.last_mut() {
            Some(last) if last.section == section => {
                last.end = frame(e);
                last.bars += (e - s) as u32;
            }
            _ => phrases.push(Phrase {
                start: frame(s),
                end: frame(e),
                bars: (e - s) as u32,
                bar,
                section,
            }),
        }
    }
    if let Some(first) = phrases.first_mut().filter(|_| lead == 0) {
        first.start = first.start.min(0.0);
    }
    phrases
}

/// Which bar (of [`BLOCK_BARS`]) phrases start on: where the sound changes most.
fn phrase_offset(bars: &[BarFeatures], bar_one: usize) -> usize {
    // Change at each bar line: the two bars after against the two before.
    let mut scores = [0.0f32; BLOCK_BARS];
    for i in 2..bars.len().saturating_sub(2) {
        let before = BarFeatures::mean(&bars[i - 2..i]);
        let after = BarFeatures::mean(&bars[i..i + 2]);
        scores[i % BLOCK_BARS] += before.distance(&after);
    }
    let best = scores.iter().copied().fold(0.0f32, f32::max);
    match scores[bar_one] >= best * BAR_ONE_PREFERENCE {
        true => bar_one,
        false => (0..BLOCK_BARS)
            .max_by(|&a, &b| scores[a].total_cmp(&scores[b]))
            .unwrap_or(bar_one),
    }
}

#[derive(Debug, Clone, Copy)]
struct BlockFeatures {
    all: BarFeatures,
    /// The first and second half, for rises.
    first: BarFeatures,
    second: BarFeatures,
}

impl BlockFeatures {
    fn of(bars: &[BarFeatures]) -> Self {
        let half = bars.len() / 2;
        Self {
            all: BarFeatures::mean(bars),
            first: BarFeatures::mean(&bars[..half.max(1).min(bars.len())]),
            second: BarFeatures::mean(&bars[half..]),
        }
    }

    fn rises(&self) -> bool {
        let ratio = |a: f32, b: f32| b / a.max(1e-4);
        ratio(self.first.loudness, self.second.loudness) >= BUILDUP_RISE
            || ratio(self.first.high, self.second.high) >= BUILDUP_RISE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Sparse,
    Middle,
    High,
}

fn name_blocks(blocks: &[BlockFeatures]) -> Vec<Section> {
    // Loudness and bass relative to the loud end of the track (not the very loudest
    // block, so one big moment doesn't make the rest look quiet).
    let reference = |value: fn(&BlockFeatures) -> f32| {
        let mut values: Vec<f32> = blocks.iter().map(value).collect();
        values.sort_by(f32::total_cmp);
        values[(values.len() * 4 / 5).min(values.len() - 1)].max(1e-4)
    };
    let loud_ref = reference(|b| b.all.loudness);
    let low_ref = reference(|b| b.all.low);
    let levels: Vec<Level> = blocks
        .iter()
        .map(|b| {
            let (loud, low) = (b.all.loudness / loud_ref, b.all.low / low_ref);
            // Kicks are missed under a heavy bass line, so bass counts as drums too.
            let drums = b.all.kicks >= DRUMS || low >= DRUM_BASS;
            match drums {
                false => Level::Sparse,
                true if loud >= HIGH_LOUDNESS && low >= HIGH_BASS => Level::High,
                true => Level::Middle,
            }
        })
        .collect();
    let n = blocks.len();
    let Some(first_high) = levels.iter().position(|&l| l == Level::High) else {
        // No clear peak: everything with drums is a groove, the rest breaks, and the
        // ends are the intro and outro.
        let mut sections: Vec<Section> = levels
            .iter()
            .map(|&l| match l {
                Level::Sparse => Section::Break,
                _ => Section::Groove,
            })
            .collect();
        sections[0] = Section::Intro;
        if n > 2 {
            sections[n - 1] = Section::Outro;
        }
        return sections;
    };
    let last_high = levels
        .iter()
        .rposition(|&l| l == Level::High)
        .unwrap_or(first_high);

    let mut sections = vec![Section::Groove; n];
    // The intro: up to the first high block, or to a break after the drums came in.
    let mut intro_end = first_high;
    for i in 1..first_high {
        if levels[i] == Level::Sparse && levels[..i].contains(&Level::Middle) {
            intro_end = i;
            break;
        }
    }
    // The outro, the same way from the end.
    let mut outro_start = last_high + 1;
    for i in (last_high + 1..n.saturating_sub(1)).rev() {
        if levels[i] == Level::Sparse && levels[i + 1..].contains(&Level::Middle) {
            outro_start = i + 1;
            break;
        }
    }
    for (i, section) in sections.iter_mut().enumerate() {
        *section = match (i, levels[i]) {
            (i, _) if i < intro_end => Section::Intro,
            (i, _) if i >= outro_start => Section::Outro,
            (_, Level::Sparse) => Section::Break,
            _ => Section::Groove,
        };
    }
    // Drops: high blocks that come after a break (or an intro without drums).
    let mut after_break = intro_end > 0 && levels[intro_end - 1] == Level::Sparse;
    for i in intro_end..outro_start {
        match sections[i] {
            Section::Break => after_break = true,
            _ if levels[i] == Level::High && after_break => {
                // The drop runs on through the high blocks after it.
                let mut j = i;
                while j < outro_start && levels[j] == Level::High {
                    sections[j] = Section::Drop;
                    j += 1;
                }
                after_break = false;
            }
            _ if levels[i] == Level::High => after_break = false,
            _ => {}
        }
    }
    // Buildups: the block before a drop, when it rises or the drums are back.
    for i in 1..n {
        if sections[i] == Section::Drop && sections[i - 1] != Section::Drop {
            let before = i - 1;
            let leads_in = levels[before] == Level::Middle || blocks[before].rises();
            // A break of one block stays a break unless it clearly rises.
            let alone = before == 0 || sections[before - 1] != Section::Break;
            if matches!(
                sections[before],
                Section::Break | Section::Groove | Section::Intro
            ) && leads_in
                && !(alone && sections[before] == Section::Break && !blocks[before].rises())
            {
                sections[before] = Section::Buildup;
            }
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{WaveformSummary, analyze_frames};
    use std::sync::Arc;

    const SR: u32 = 48_000;
    const BPM: f64 = 120.0;

    /// A track built bar by bar: (loudness of each band, kicks on).
    fn track(bars: &[(f32, bool)]) -> (TrackAnalysis, BeatGrid) {
        let grid = BeatGrid::from_bpm(BPM, 0.0, SR);
        let bar = grid.period * 4.0;
        let frames = (bars.len() as f64 * bar) as u64;
        let mut analysis = analyze_frames(std::iter::empty(), SR, 0);
        let per_bin = 64u64;
        let bins: Vec<[u8; 4]> = (0..frames / per_bin)
            .map(|i| {
                let bar_index = ((i * per_bin) as f64 / bar) as usize;
                let v = (bars[bar_index.min(bars.len() - 1)].0 * 255.0) as u8;
                [v, v, v, v]
            })
            .collect();
        analysis.frames = frames;
        analysis.waveform = Arc::new(WaveformSummary {
            sample_rate: SR,
            frames,
            frames_per_bin: per_bin as u32,
            levels: vec![bins],
        });
        analysis.kicks = (0..bars.len() * 4)
            .filter(|&beat| bars[beat / 4].1)
            .map(|beat| grid.frame_of(beat as f64) as u64)
            .collect();
        (analysis, grid)
    }

    fn sections(p: &[Phrase]) -> Vec<(Section, u32)> {
        p.iter().map(|p| (p.section, p.bars)).collect()
    }

    fn repeat(bars: usize, level: f32, kicks: bool) -> Vec<(f32, bool)> {
        vec![(level, kicks); bars]
    }

    #[test]
    fn names_an_extended_mix() {
        let mut bars = Vec::new();
        bars.extend(repeat(16, 0.4, true)); // drums-only intro
        bars.extend(repeat(16, 0.8, true)); // groove
        bars.extend(repeat(8, 0.3, false)); // breakdown
        bars.extend((0..8).map(|i| (0.3 + i as f32 * 0.06, false))); // rising
        bars.extend(repeat(16, 0.85, true)); // drop
        bars.extend(repeat(16, 0.4, true)); // outro
        let (analysis, grid) = track(&bars);
        let p = phrases(&analysis, &grid);
        assert_eq!(
            sections(&p),
            vec![
                (Section::Intro, 16),
                (Section::Groove, 16),
                (Section::Break, 8),
                (Section::Buildup, 8),
                (Section::Drop, 16),
                (Section::Outro, 16),
            ]
        );
        // Phrases tile the track on its bar lines.
        assert_eq!(p[0].start, 0.0);
        let bar = grid.period * 4.0;
        for w in p.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
        assert_eq!(p[2].start, 32.0 * bar);
        assert_eq!(at(&p, 33.5 * bar).map(|(i, _)| i), Some(2));
        assert_eq!(p[2].bar_at(33.5 * bar), 2);
        assert_eq!(p[2].bar_at(39.99 * bar), 8);
    }

    #[test]
    fn phrases_follow_the_music_not_the_count() {
        // A four-bar pickup before everything, so the changes land on bar 5, 13, ...
        let mut bars = repeat(4, 0.2, false);
        bars.extend(repeat(16, 0.4, true));
        bars.extend(repeat(8, 0.3, false));
        bars.extend(repeat(16, 0.9, true));
        bars.extend(repeat(16, 0.4, true));
        let (analysis, grid) = track(&bars);
        let p = phrases(&analysis, &grid);
        let bar = grid.period * 4.0;
        assert!(
            p.iter().any(|p| (p.start - 20.0 * bar).abs() < 1.0),
            "{:?}",
            sections(&p)
        );
        assert_eq!(p.last().map(|p| p.section), Some(Section::Outro));
        assert!(p.iter().any(|p| p.section == Section::Drop));
    }

    #[test]
    fn steady_tracks_are_grooves_and_short_ones_have_none() {
        let (analysis, grid) = track(&repeat(48, 0.8, true));
        let p = phrases(&analysis, &grid);
        assert!(
            p.iter().all(|p| p.section == Section::Groove),
            "{:?}",
            sections(&p)
        );
        let (analysis, grid) = track(&repeat(8, 0.8, true));
        assert!(phrases(&analysis, &grid).is_empty());
    }
}
