// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads cues, loops, beatgrids and crates from other DJ software. Only ever reads:
//! nothing here writes to another program's files.
//!
//! Positions come out in seconds on Onset's own timeline. Programs disagree about where
//! an MP3 starts (see [`mp3`]), so each reader corrects for that.
//!
//! The files come from anywhere, so every read is bounds-checked: damaged data gives
//! less, or nothing, and never panics.

pub mod mp3;
pub mod serato;

/// A cue point or a saved loop.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedCue {
    /// Its slot in the other program, from 0. Cues and loops are numbered separately.
    pub slot: u8,
    /// Seconds.
    pub start: f64,
    /// Where it loops back; `None` for a cue point.
    pub end: Option<f64>,
    pub name: String,
    /// 0xRRGGBB.
    pub color: Option<u32>,
}

/// A beatgrid with one steady tempo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImportedGrid {
    pub bpm: f64,
    /// A beat, in seconds.
    pub anchor: f64,
}

/// What another program knows about one track.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportedTrack {
    pub cues: Vec<ImportedCue>,
    pub grid: Option<ImportedGrid>,
    /// It has a beatgrid with several tempos, which can't be brought across.
    pub flexible_grid: bool,
}

/// Give imported cues the 8 slots there are: cue points keep theirs; loops, and cues
/// whose slot is taken or too high, go in the free ones in order. Returns the slots and
/// how many didn't fit.
pub fn assign_slots(cues: &[ImportedCue], slots: usize) -> (Vec<(usize, &ImportedCue)>, usize) {
    let mut taken: Vec<Option<&ImportedCue>> = vec![None; slots];
    let mut waiting = Vec::new();
    for cue in cues {
        match taken.get_mut(cue.slot as usize) {
            Some(slot @ None) if cue.end.is_none() => *slot = Some(cue),
            _ => waiting.push(cue),
        }
    }
    let mut waiting = waiting.into_iter();
    for slot in taken.iter_mut().filter(|slot| slot.is_none()) {
        *slot = waiting.next();
    }
    let placed = taken
        .into_iter()
        .enumerate()
        .filter_map(|(slot, cue)| Some((slot, cue?)))
        .collect();
    (placed, waiting.count())
}

/// Reads big-endian values from the front of a slice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_be_bytes)
    }

    pub fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits)
    }

    /// Up to a zero byte, which is skipped.
    pub fn until_zero(&mut self) -> Option<&'a [u8]> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let text = self.take(end)?;
        self.take(1)?;
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(slot: u8, looped: bool) -> ImportedCue {
        ImportedCue {
            slot,
            start: slot as f64,
            end: looped.then_some(slot as f64 + 1.0),
            name: String::new(),
            color: None,
        }
    }

    #[test]
    fn cues_keep_their_slots_and_loops_fill_the_gaps() {
        let cues = [cue(0, false), cue(2, false), cue(0, true), cue(1, true)];
        let (placed, left) = assign_slots(&cues, 8);
        let slots: Vec<_> = placed
            .iter()
            .map(|(slot, c)| (*slot, c.slot, c.end.is_some()))
            .collect();
        assert_eq!(
            slots,
            [(0, 0, false), (1, 0, true), (2, 2, false), (3, 1, true)]
        );
        assert_eq!(left, 0);
    }

    #[test]
    fn cues_that_dont_fit_are_counted() {
        let cues: Vec<_> = (0..7)
            .map(|i| cue(i, false))
            .chain([cue(9, false), cue(0, true), cue(1, true)])
            .collect();
        let (placed, left) = assign_slots(&cues, 8);
        assert_eq!(placed.len(), 8);
        assert_eq!(placed[7].1.slot, 9);
        assert_eq!(left, 2);
    }
}
