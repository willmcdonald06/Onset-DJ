// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stems: a track's vocals, melody, bass and drums, muted and unmuted live.
//!
//! A [`StemSet`] holds the four stems of one loaded track, compressed with
//! [`stem_codec`](crate::stem_codec). The loader builds it off the audio thread and
//! hands it over like a track; the deck decodes blocks on demand into a small cache.
//!
//! # Playing stems by subtraction
//!
//! The deck plays the full mix as usual and *subtracts* each muted stem from it:
//! `out = mix − Σ (1 − gainᵢ) · stemᵢ`. With every stem on, you hear the original file
//! untouched (separation never colours a track you aren't using stems on), only muted
//! stems are decoded (so the usual case costs nothing), and a stem fades in or out
//! smoothly. Muting everything leaves the separator's residual, the small part of the
//! mix no stem claimed, which is usually inaudible under the next track.
//!
//! Stems are applied to the source frames, before time-stretching, so key lock costs
//! the same with stems as without.
//!
//! # RT safety
//!
//! [`StemSet`] reads and everything on [`StemPlayer`] except `new` are **RT-safe**:
//! the cache is preallocated and each miss decodes one fixed-size block. Dropping a
//! `StemSet` frees memory, so the loader keeps a reference to every set it hands over,
//! as for tracks.

use std::sync::{Arc, OnceLock};

use crate::stem_codec::{BLOCK_FRAMES, EncodedStem};
use crate::track::TrackId;

/// Stems per track.
pub const STEM_COUNT: usize = 4;
/// Fade time when a stem is muted or unmuted.
pub const STEM_RAMP_SECONDS: f32 = 0.012;
/// Decoded blocks cached per stem: enough for an interpolation window across a block
/// boundary at both ends of a loop.
const CACHE_SLOTS: usize = 4;
/// Cached blocks are known by their chunk, shifted up this far, and their block in it.
const CHUNK_SHIFT: u32 = 40;
/// Stems must be there this many frames ahead of the playhead to be taken out: time for
/// the fade, and for the stretcher, which reads ahead.
const LOOK_AHEAD: i64 = 12_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stem {
    Vocals,
    Melody,
    Bass,
    Drums,
}

impl Stem {
    /// In storage order (the order of channel pairs in a stems file).
    pub const ALL: [Stem; STEM_COUNT] = [Stem::Vocals, Stem::Melody, Stem::Bass, Stem::Drums];

    pub const fn index(self) -> usize {
        match self {
            Stem::Vocals => 0,
            Stem::Melody => 1,
            Stem::Bass => 2,
            Stem::Drums => 3,
        }
    }

    /// Short upper-case label for buttons.
    pub const fn label(self) -> &'static str {
        match self {
            Stem::Vocals => "VOCAL",
            Stem::Melody => "MELODY",
            Stem::Bass => "BASS",
            Stem::Drums => "DRUMS",
        }
    }
}

/// A track's stems, in chunks of equal length that are filled in as they are separated,
/// in any order. Filling one in is **not** RT-safe; reading is (an atomic load).
#[derive(Debug)]
pub struct StemData {
    chunk_frames: u64,
    chunks: Box<[OnceLock<[EncodedStem; STEM_COUNT]>]>,
}

impl StemData {
    /// No stems yet, and room for `chunks` of `chunk_frames` each.
    pub fn empty(chunk_frames: u64, chunks: usize) -> Self {
        Self {
            chunk_frames: chunk_frames.max(1),
            chunks: (0..chunks).map(|_| OnceLock::new()).collect(),
        }
    }

    /// All there at once, as one chunk.
    pub fn whole(stems: [EncodedStem; STEM_COUNT]) -> Self {
        let data = Self::empty(u64::MAX, 1);
        data.fill(0, stems);
        data
    }

    /// Fill in a chunk. Once filled it stays as it is.
    pub fn fill(&self, chunk: usize, stems: [EncodedStem; STEM_COUNT]) {
        if let Some(slot) = self.chunks.get(chunk) {
            let _ = slot.set(stems);
        }
    }

    /// Whether the stems are there at `frame`. Outside the track there is nothing to
    /// wait for. RT-safe.
    pub fn ready(&self, frame: i64) -> bool {
        let Ok(frame) = u64::try_from(frame) else {
            return true;
        };
        let chunk = (frame / self.chunk_frames) as usize;
        self.chunks.get(chunk).is_none_or(|c| c.get().is_some())
    }

    pub fn complete(&self) -> bool {
        self.chunks.iter().all(|c| c.get().is_some())
    }

    /// Which chunks are there, in order.
    pub fn filled(&self) -> impl ExactSizeIterator<Item = bool> {
        self.chunks.iter().map(|c| c.get().is_some())
    }

    pub fn chunk_frames(&self) -> u64 {
        self.chunk_frames
    }

    /// Memory used by the compressed stems so far.
    pub fn compressed_bytes(&self) -> usize {
        self.chunks
            .iter()
            .filter_map(OnceLock::get)
            .flatten()
            .map(EncodedStem::compressed_bytes)
            .sum()
    }
}

/// The four stems of one loaded track.
#[derive(Debug)]
pub struct StemSet {
    track: TrackId,
    data: Arc<StemData>,
    /// Track frame `f` lines up with stem frame `f + offset`.
    offset: i64,
}

impl StemSet {
    /// `offset`: stem frames ahead of the track (see [`StemSet::offset`]).
    pub fn new(track: TrackId, stems: [EncodedStem; STEM_COUNT], offset: i64) -> Self {
        Self::shared(track, Arc::new(StemData::whole(stems)), offset)
    }

    /// Stems that may still be arriving, and may be on other decks too.
    pub fn shared(track: TrackId, data: Arc<StemData>, offset: i64) -> Self {
        Self {
            track,
            data,
            offset,
        }
    }

    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The same stems shifted to a new offset.
    pub fn with_offset(self, offset: i64) -> Self {
        Self { offset, ..self }
    }

    /// Track frame `f` lines up with stem frame `f + offset`.
    pub fn offset(&self) -> i64 {
        self.offset
    }

    pub fn data(&self) -> &Arc<StemData> {
        &self.data
    }

    /// Whether the stems are there at track frame `frame`. RT-safe.
    pub fn ready(&self, frame: i64) -> bool {
        self.data.ready(frame.saturating_add(self.offset))
    }

    /// Memory used by the compressed stems.
    pub fn compressed_bytes(&self) -> usize {
        self.data.compressed_bytes()
    }
}

/// Decoded blocks of one stem. RT-safe after creation.
pub struct StemCache {
    blocks: [i64; CACHE_SLOTS],
    lengths: [usize; CACHE_SLOTS],
    used: [u64; CACHE_SLOTS],
    data: Box<[f32]>,
    clock: u64,
    last: usize,
}

impl Default for StemCache {
    fn default() -> Self {
        Self::new()
    }
}

impl StemCache {
    /// Not RT-safe: allocates the cache.
    pub fn new() -> Self {
        Self {
            blocks: [-1; CACHE_SLOTS],
            lengths: [0; CACHE_SLOTS],
            used: [0; CACHE_SLOTS],
            data: vec![0.0; CACHE_SLOTS * BLOCK_FRAMES * 2].into_boxed_slice(),
            clock: 0,
            last: 0,
        }
    }

    pub fn clear(&mut self) {
        self.blocks = [-1; CACHE_SLOTS];
    }

    /// Stem frame `frame` (silence outside the stem, and where it isn't there yet).
    /// RT-safe; a cache miss decodes one block.
    #[inline]
    pub fn frame(&mut self, data: &StemData, stem: Stem, frame: i64) -> (f32, f32) {
        if frame < 0 {
            return (0.0, 0.0);
        }
        let chunk = frame as u64 / data.chunk_frames;
        let frame = frame as u64 % data.chunk_frames;
        let block = frame / BLOCK_FRAMES as u64;
        let within = (frame % BLOCK_FRAMES as u64) as usize;
        let key = (chunk << CHUNK_SHIFT | block) as i64;
        let slot = match self.blocks[self.last] == key {
            true => self.last,
            false => {
                let stems = data.chunks.get(chunk as usize).and_then(OnceLock::get);
                let Some(stems) = stems else {
                    return (0.0, 0.0);
                };
                self.find_or_decode(&stems[stem.index()], key, block as usize)
            }
        };
        if within >= self.lengths[slot] {
            return (0.0, 0.0);
        }
        let base = slot * BLOCK_FRAMES * 2 + within * 2;
        (self.data[base], self.data[base + 1])
    }

    fn find_or_decode(&mut self, stem: &EncodedStem, key: i64, block: usize) -> usize {
        self.clock += 1;
        let slot = match self.blocks.iter().position(|&b| b == key) {
            Some(slot) => slot,
            None => {
                let mut oldest = 0;
                for slot in 1..CACHE_SLOTS {
                    if self.used[slot] < self.used[oldest] {
                        oldest = slot;
                    }
                }
                let out =
                    &mut self.data[oldest * BLOCK_FRAMES * 2..(oldest + 1) * BLOCK_FRAMES * 2];
                self.lengths[oldest] = stem.block(block, out);
                self.blocks[oldest] = key;
                oldest
            }
        };
        self.used[slot] = self.clock;
        self.last = slot;
        slot
    }
}

/// Mute state of a deck's stems, as the UI sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StemsSnapshot {
    /// There are stems for the current track, though perhaps not all of them yet.
    pub available: bool,
    /// They are there at the playhead.
    pub ready: bool,
    pub muted: [bool; STEM_COUNT],
}

/// A deck's stems: the loaded set, mute state, gain ramps and decode caches.
pub(crate) struct StemPlayer {
    set: Option<Arc<StemSet>>,
    muted: [bool; STEM_COUNT],
    /// Current gain of each stem (1 = playing, 0 = muted).
    gain: [f32; STEM_COUNT],
    /// Gain at the start and end of the frames being read now.
    from: [f32; STEM_COUNT],
    to: [f32; STEM_COUNT],
    /// Some stem is (or is fading) below full gain: subtraction is needed.
    engaged: bool,
    step: f32,
    caches: [StemCache; STEM_COUNT],
}

impl StemPlayer {
    /// Not RT-safe: allocates the caches.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            set: None,
            muted: [false; STEM_COUNT],
            gain: [1.0; STEM_COUNT],
            from: [1.0; STEM_COUNT],
            to: [1.0; STEM_COUNT],
            engaged: false,
            step: 1.0 / (STEM_RAMP_SECONDS * sample_rate as f32).max(1.0),
            caches: std::array::from_fn(|_| StemCache::new()),
        }
    }

    /// A new track is loading: drop the old stems and unmute everything, ready for the
    /// new track's stems.
    pub fn reset(&mut self) {
        self.set = None;
        self.muted = [false; STEM_COUNT];
        self.gain = [1.0; STEM_COUNT];
        self.from = self.gain;
        self.to = self.gain;
        self.engaged = false;
        for cache in &mut self.caches {
            cache.clear();
        }
    }

    /// Stems for the loaded track arrived. Stems muted while they were loading fade
    /// out from here.
    pub fn attach(&mut self, set: Arc<StemSet>) {
        if self.set.replace(set).is_none() {
            self.gain = [1.0; STEM_COUNT];
        }
        for cache in &mut self.caches {
            cache.clear();
        }
    }

    /// Whether all the stems of `track` are attached.
    pub fn complete(&self, track: TrackId) -> bool {
        let own = self.set.as_ref();
        own.is_some_and(|own| own.track == track && own.data.complete())
    }

    /// Whether these very stems are attached.
    pub fn has(&self, set: &StemSet) -> bool {
        self.set
            .as_ref()
            .is_some_and(|own| own.track == set.track && Arc::ptr_eq(&own.data, &set.data))
    }

    pub fn set_muted(&mut self, stem: Stem, muted: bool) {
        self.muted[stem.index()] = muted;
    }

    pub fn is_muted(&self, stem: Stem) -> bool {
        self.muted[stem.index()]
    }

    /// Mute every stem but `stem`; if that is already how it is, unmute them all.
    pub fn solo(&mut self, stem: Stem) {
        let alone = Stem::ALL
            .iter()
            .all(|&other| self.is_muted(other) == (other != stem));
        for other in Stem::ALL {
            let muted = !alone && other != stem;
            self.set_muted(other, muted);
        }
    }

    /// `position`: the playhead.
    pub fn snapshot(&self, position: i64) -> StemsSnapshot {
        StemsSnapshot {
            available: self.set.is_some(),
            ready: self.set.as_ref().is_some_and(|set| set.ready(position)),
            muted: self.muted,
        }
    }

    /// Advance the gain ramps over the next `frames` output frames, read from `position`
    /// on (or backwards from it). Call once before reading the source frames for them.
    ///
    /// Where the stems aren't there yet the whole mix plays. Muted stems fade back in
    /// before the playhead gets there, and out again after.
    pub fn begin(&mut self, frames: usize, position: f64, reverse: bool) {
        self.from = self.gain;
        let at = position as i64;
        let ahead = match reverse {
            true => at - LOOK_AHEAD,
            false => at + LOOK_AHEAD,
        };
        let ready = self
            .set
            .as_ref()
            .is_some_and(|set| set.ready(at) && set.ready(ahead));
        let span = self.step * frames as f32;
        for (gain, &muted) in self.gain.iter_mut().zip(&self.muted) {
            let target = match muted && ready {
                true => 0.0,
                false => 1.0,
            };
            let delta = target - *gain;
            if delta.abs() <= span {
                *gain = target;
            } else {
                *gain += span * delta.signum();
            }
        }
        self.to = self.gain;
        self.engaged = self.set.is_some() && self.from.iter().chain(&self.to).any(|&g| g < 1.0);
    }

    /// Track frame `frame` of the mix (`mix`) with the muted stems taken out. `t` is how
    /// far through the current ramp (0..1) this frame is heard.
    #[inline]
    pub fn apply(&mut self, frame: i64, t: f32, mix: (f32, f32)) -> (f32, f32) {
        if !self.engaged {
            return mix;
        }
        let Some(set) = &self.set else {
            return mix;
        };
        let (mut l, mut r) = mix;
        let at = frame + set.offset;
        for s in 0..STEM_COUNT {
            let gain = self.from[s] + (self.to[s] - self.from[s]) * t;
            let cut = 1.0 - gain;
            if cut <= 0.0 {
                continue;
            }
            let (sl, sr) = self.caches[s].frame(&set.data, Stem::ALL[s], at);
            l -= cut * sl;
            r -= cut * sr;
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stem_codec::StemEncoder;

    fn encoded(samples: &[f32]) -> EncodedStem {
        let mut encoder = StemEncoder::new(1.0);
        encoder.push(samples, samples);
        encoder.finish()
    }

    /// Four stems, each a constant level, so the mix is their sum.
    fn set(offset: i64) -> Arc<StemSet> {
        let n = BLOCK_FRAMES * 3;
        let stems = [0.1, 0.2, 0.3, 0.4].map(|level| encoded(&vec![level; n]));
        Arc::new(StemSet::new(TrackId(1), stems, offset))
    }

    #[test]
    fn unmuted_stems_leave_the_mix_alone() {
        let mut player = StemPlayer::new(48_000);
        player.attach(set(0));
        player.begin(64, 0.0, false);
        assert_eq!(player.apply(10, 0.0, (1.0, 1.0)), (1.0, 1.0));
    }

    #[test]
    fn muting_fades_the_stem_out_of_the_mix() {
        let mut player = StemPlayer::new(48_000);
        player.attach(set(0));
        player.set_muted(Stem::Bass, true);
        let ramp_frames = (STEM_RAMP_SECONDS * 48_000.0) as usize;
        let mut last = 1.0;
        for block in 0..(ramp_frames / 64 + 2) {
            player.begin(64, 0.0, false);
            let (l, _) = player.apply(block as i64 * 64, 1.0, (1.0, 1.0));
            assert!(l <= last + 1e-6 && last - l < 0.3 * 64.0 / ramp_frames as f32 + 1e-3);
            last = l;
        }
        assert!((last - 0.7).abs() < 1e-3, "{last}");
        // Past the end of the stems nothing is subtracted.
        assert_eq!(
            player.apply(BLOCK_FRAMES as i64 * 5, 1.0, (1.0, 1.0)),
            (1.0, 1.0)
        );
        player.reset();
        player.begin(64, 0.0, false);
        assert_eq!(player.apply(10, 1.0, (1.0, 1.0)), (1.0, 1.0));
        assert!(!player.is_muted(Stem::Bass));
    }

    #[test]
    fn solo_toggles_between_one_stem_and_all() {
        let mut player = StemPlayer::new(48_000);
        player.solo(Stem::Vocals);
        assert_eq!(player.snapshot(0).muted, [false, true, true, true]);
        player.solo(Stem::Vocals);
        assert_eq!(player.snapshot(0).muted, [false; 4]);
        player.set_muted(Stem::Vocals, true);
        player.solo(Stem::Drums);
        assert_eq!(player.snapshot(0).muted, [true, true, true, false]);
    }

    #[test]
    fn offset_shifts_the_stems_against_the_track() {
        let mut player = StemPlayer::new(48_000);
        player.attach(set(-100));
        player.set_muted(Stem::Drums, true);
        for _ in 0..100 {
            player.begin(64, 0.0, false);
        }
        // Track frame 50 is stem frame -50: before the stems start.
        assert_eq!(player.apply(50, 1.0, (1.0, 1.0)), (1.0, 1.0));
        let (l, _) = player.apply(150, 1.0, (1.0, 1.0));
        assert!((l - 0.6).abs() < 1e-3);
    }

    #[test]
    fn cache_survives_jumping_between_blocks() {
        let n = BLOCK_FRAMES * 8;
        let ramp: Vec<f32> = (0..n).map(|i| i as f32 / n as f32).collect();
        let data = StemData::whole([0.0; 4].map(|_| encoded(&ramp)));
        let mut cache = StemCache::new();
        for &frame in &[0, 5000, 1, 8000, 1023, 1024, 7000, 0, n as i64 - 1] {
            let (l, _) = cache.frame(&data, Stem::Bass, frame);
            let want = (ramp[frame as usize] * 32767.0).round() * (1.0 / 32767.0);
            assert!((l - want).abs() < 1e-6, "frame {frame}");
        }
        assert_eq!(cache.frame(&data, Stem::Bass, n as i64), (0.0, 0.0));
        assert_eq!(cache.frame(&data, Stem::Bass, -1), (0.0, 0.0));
    }

    /// Two of three chunks are there, the middle one missing.
    fn partial() -> (Arc<StemData>, Arc<StemSet>) {
        let chunk = 30_000;
        let data = Arc::new(StemData::empty(chunk as u64, 3));
        for i in [0, 2] {
            let level = 0.1 * (i + 1) as f32;
            data.fill(i, [level; 4].map(|v| encoded(&vec![v; chunk])));
        }
        let set = Arc::new(StemSet::shared(TrackId(1), Arc::clone(&data), 0));
        (data, set)
    }

    #[test]
    fn chunks_arrive_in_any_order() {
        let (data, set) = partial();
        assert!(set.ready(29_999) && !set.ready(30_000) && set.ready(60_000));
        assert!(set.ready(-1) && set.ready(90_000), "outside the track");
        assert!(!data.complete());
        assert_eq!(data.filled().collect::<Vec<_>>(), [true, false, true]);
        let mut cache = StemCache::new();
        let mut level = |frame| cache.frame(&data, Stem::Drums, frame).0;
        assert!((level(29_999) - 0.1).abs() < 1e-3);
        assert_eq!(level(30_000), 0.0);
        assert!((level(60_000) - 0.3).abs() < 1e-3);
        data.fill(1, [0.2; 4].map(|v| encoded(&vec![v; 30_000])));
        // Not remembered as missing.
        assert!((level(30_000) - 0.2).abs() < 1e-3);
        assert!(data.complete());
        // Filled is filled.
        data.fill(1, [0.9; 4].map(|v| encoded(&vec![v; 30_000])));
        assert!((level(31_500) - 0.2).abs() < 1e-3);
    }

    #[test]
    fn the_mix_fades_back_where_stems_are_missing() {
        let (data, set) = partial();
        let mut player = StemPlayer::new(48_000);
        player.attach(set);
        player.set_muted(Stem::Vocals, true);
        // Play through it all. The stems are 0.1, missing and 0.3, the mix is 1.
        let (mut last, mut biggest) = (1.0f32, 0.0f32);
        let mut heard = Vec::new();
        for block in 0..90_000 / 64 {
            let start = block * 64;
            player.begin(64, f64::from(start), false);
            for i in 0..64 {
                let t = i as f32 / 64.0;
                let (l, _) = player.apply(i64::from(start + i), t, (1.0, 1.0));
                biggest = biggest.max((l - last).abs());
                last = l;
                heard.push(l);
            }
        }
        assert!((heard[10_000] - 0.9).abs() < 1e-3, "{}", heard[10_000]);
        assert_eq!(heard[29_990], 1.0, "back before the gap");
        assert_eq!(heard[45_000], 1.0);
        assert!((heard[70_000] - 0.7).abs() < 1e-3);
        assert!(biggest < 0.01, "a click of {biggest}");
        assert!(!player.snapshot(45_000).ready && player.snapshot(70_000).ready);
        data.fill(1, [0.2; 4].map(|v| encoded(&vec![v; 30_000])));
        assert!(player.snapshot(45_000).ready);
    }
}
