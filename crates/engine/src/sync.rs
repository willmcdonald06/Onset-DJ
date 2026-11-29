// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tempo and phase sync between the decks, using their beatgrids, as in Serato or
//! Rekordbox.
//!
//! - Each deck has SYNC on or off. Among synced decks one is the **master**; the
//!   others follow its tempo and beat phase.
//! - Turning SYNC on when no deck leads makes another deck with a track the master
//!   (and syncs it too): a playing one first, else the deck across (A↔B, C↔D);
//!   with no such deck, the deck becomes master itself.
//! - A follower takes its rate from the master every callback, and a small rate
//!   correction steers out phase drift, so the decks stay locked without audible
//!   jumps. Turning SYNC on while both play lines the follower up at once.
//! - Tempo changes on any synced deck move them all: on a follower they are passed to
//!   the master.
//! - Turning SYNC off keeps the deck's current tempo (its fader moves there). If the
//!   master turns SYNC off, another synced deck (a playing one first) becomes master.
//! - Nudging (or scratching) a follower or the master sets where the follower sits
//!   against the master's beat: the phase correction holds the offset the hand left,
//!   rather than pulling back to the beatgrids. That is what a nudge is for: fixing
//!   the sync when the grids are slightly off. Turning SYNC on again or loading a
//!   track forgets the offset.
//! - Starting a following deck lands it on the master's beat (plus that offset).
//! - Master moves to a synced deck that is playing: when the master stops (paused,
//!   or its track ends) while a follower plays, or when a new track is loaded onto
//!   the master (or it is ejected), a follower takes over at the tempo it is playing.
//!   So the tempo carries on from track to track and never jumps to a new track's BPM.
//!
//! # RT safety
//!
//! **RT-safe**: arithmetic on the decks' state.

use crate::deck::{DECKS, Deck, DeckId};
use crate::grid::wrap_half;

/// The phase correction aims to close an error over this long.
const PHASE_CORRECTION_SECONDS: f64 = 0.5;
/// Largest rate offset the phase correction may apply.
const MAX_PHASE_CORRECTION: f64 = 0.04;

type Decks = [Deck; DECKS];

/// The deck across from `index` in its row (A↔B, C↔D).
fn across(index: usize) -> usize {
    DeckId::ALL[index].other().index()
}

/// `index`'s fellow decks, the one across first.
fn others(index: usize) -> impl Iterator<Item = usize> {
    let first = across(index);
    std::iter::once(first).chain((0..DECKS).filter(move |&i| i != index && i != first))
}

/// Which deck leads, if any deck is synced.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Sync {
    master: Option<usize>,
    /// Where each follower sits against the master's beat, in beats (as
    /// [`phase_error`] measures it), set by nudging. The correction holds this.
    offsets: [f64; DECKS],
}

impl Sync {
    pub fn master(&self) -> Option<usize> {
        self.master
    }

    /// Whether `deck` follows the master.
    pub fn is_follower(&self, decks: &Decks, deck: usize) -> bool {
        decks[deck].sync_lock() && self.master.is_some_and(|m| m != deck)
    }

    /// Turn SYNC on or off for `deck`.
    pub fn set(&mut self, decks: &mut Decks, deck: usize, on: bool) {
        match on {
            true => self.enable(decks, deck),
            false => self.disable(decks, deck),
        }
    }

    fn enable(&mut self, decks: &mut Decks, deck: usize) {
        if decks[deck].sync_lock() {
            return;
        }
        decks[deck].set_sync_lock(true);
        self.offsets[deck] = 0.0;
        let master = match self.master {
            Some(master) => master,
            // Nobody leads yet: another deck does if it has a track to follow, a
            // playing one first.
            None => {
                let leads = |i: &usize| decks[*i].has_track() && decks[*i].grid().is_some();
                let partner = others(deck)
                    .filter(leads)
                    .find(|&i| decks[i].is_moving())
                    .or_else(|| others(deck).find(leads));
                match partner {
                    Some(partner) => {
                        decks[partner].set_sync_lock(true);
                        self.offsets[partner] = 0.0;
                        partner
                    }
                    None => deck,
                }
            }
        };
        self.master = Some(master);
        if master != deck {
            match_tempo(decks, master, deck);
            if decks[deck].is_moving() {
                self.align_phase(decks, deck);
            }
        }
    }

    fn disable(&mut self, decks: &mut Decks, deck: usize) {
        if !decks[deck].sync_lock() {
            return;
        }
        decks[deck].set_sync_lock(false);
        self.offsets[deck] = 0.0;
        if self.master == Some(deck) {
            match next_master(decks, deck, |_| true) {
                // A follower leads now, at the tempo it was following.
                Some(to) => self.hand_over(decks, to),
                None => self.master = None,
            }
        } else if !decks.iter().any(Deck::sync_lock) {
            self.master = None;
        }
    }

    /// A tempo fader moved on `deck`. On a follower it sets the group tempo: the
    /// master moves so the follower ends up at the rate the fader asks for.
    pub fn tempo_changed(&mut self, decks: &mut Decks, deck: usize) {
        let Some(master) = self.master else {
            return;
        };
        if master == deck || !decks[deck].sync_lock() {
            return;
        }
        let (Some(follower_grid), Some(master_grid)) = (decks[deck].grid(), decks[master].grid())
        else {
            return;
        };
        let wanted = decks[deck].fader_rate() as f64;
        let master_rate = wanted * master_grid.period / follower_grid.period;
        decks[master].set_rate_with_fader(master_rate as f32);
    }

    /// `deck` is about to get a new track (or be ejected). If it leads and another
    /// deck follows with a track of its own, that deck takes over first, so the new
    /// track's tempo doesn't move it.
    pub fn before_load(&mut self, decks: &mut Decks, deck: usize) {
        // A new track has its own grid: an offset nudged for the old one means nothing.
        self.offsets[deck] = 0.0;
        if self.master == Some(deck) {
            match next_master(decks, deck, Deck::has_track) {
                Some(to) => {
                    // The other followers keep the offsets they were nudged to.
                    self.hand_over(decks, to);
                    self.offsets[deck] = 0.0;
                }
                None => self.offsets = [0.0; DECKS],
            }
        }
    }

    fn hand_over(&mut self, decks: &mut Decks, to: usize) {
        decks[to].become_master();
        // Offsets were measured against the old master; seen from the new one, each
        // follower is off by its own offset less the new master's (and the old master
        // by minus the new master's).
        let shift = self.offsets[to];
        if let Some(old) = self.master {
            self.offsets[old] = 0.0;
        }
        for offset in &mut self.offsets {
            *offset -= shift;
        }
        self.offsets[to] = 0.0;
        self.master = Some(to);
    }

    /// Update the followers' rates and phase corrections. Call once per callback.
    pub fn update(&mut self, decks: &mut Decks, sample_rate: u32) {
        let Some(mut master) = self.master else {
            return;
        };
        // The deck that is playing leads: hand over when the master stops.
        if !decks[master].is_moving() {
            if let Some(to) = next_master(decks, master, Deck::is_moving) {
                self.hand_over(decks, to);
                master = to;
            }
        }
        for follower in 0..DECKS {
            if follower == master || !decks[follower].sync_lock() {
                continue;
            }
            let rate = matched_rate(decks, master, follower);
            let both_moving = decks[master].is_moving() && decks[follower].is_moving();
            let error = phase_error(decks, master, follower);
            // While a hand is on the follower or the master, follow it: wherever it
            // leaves the phase is the new offset to hold.
            if decks[follower].is_adjusting() || decks[master].is_adjusting() {
                if let (true, Some(error)) = (both_moving, error) {
                    self.offsets[follower] = error;
                }
                decks[follower].set_sync_rates(rate, 0.0);
                continue;
            }
            let correction = match (both_moving, error, decks[follower].grid()) {
                (true, Some(error), Some(grid)) => {
                    let frames = wrap_half(error - self.offsets[follower]) * grid.period;
                    (frames / (PHASE_CORRECTION_SECONDS * sample_rate as f64))
                        .clamp(-MAX_PHASE_CORRECTION, MAX_PHASE_CORRECTION)
                        as f32
                }
                _ => 0.0,
            };
            decks[follower].set_sync_rates(rate, correction);
        }
    }
}

/// A synced deck other than `master` to lead next, among those `ok` accepts: a
/// playing one first, the deck across first.
fn next_master(decks: &Decks, master: usize, ok: impl Fn(&Deck) -> bool) -> Option<usize> {
    let candidate = |i: &usize| decks[*i].sync_lock() && ok(&decks[*i]);
    others(master)
        .filter(candidate)
        .find(|&i| decks[i].is_moving())
        .or_else(|| others(master).find(candidate))
}

/// The rate at which `follower` matches `master`'s current tempo.
fn matched_rate(decks: &Decks, master: usize, follower: usize) -> Option<f32> {
    let master = &decks[master];
    let (master_grid, follower_grid) = (master.grid()?, decks[follower].grid()?);
    if !master.has_track() {
        return None;
    }
    // BPM ∝ 1 / period, so matching BPMs means scaling by the period ratio.
    Some((master.tempo_rate() as f64 * follower_grid.period / master_grid.period) as f32)
}

/// Set `follower`'s tempo to `master`'s right away (the per-callback update keeps it
/// there).
fn match_tempo(decks: &mut Decks, master: usize, follower: usize) {
    let rate = matched_rate(decks, master, follower);
    decks[follower].set_sync_rates(rate, 0.0);
}

/// How far `follower` is behind `master`, in beats, within ±half a beat. Positive
/// means the follower must move forward.
fn phase_error(decks: &Decks, master: usize, follower: usize) -> Option<f64> {
    let master = &decks[master];
    let deck = &decks[follower];
    let master_phase = master.grid()?.phase(master.target_position());
    let follower_phase = deck.grid()?.phase(deck.target_position());
    Some(wrap_half(master_phase - follower_phase))
}

impl Sync {
    /// Jump `follower` onto the master's beat phase (plus the nudged offset), if the
    /// master is playing.
    pub fn align_phase(&self, decks: &mut Decks, follower: usize) {
        let Some(master) = self.master.filter(|&m| m != follower) else {
            return;
        };
        if !decks[master].is_moving() {
            return;
        }
        let (Some(error), Some(grid)) =
            (phase_error(decks, master, follower), decks[follower].grid())
        else {
            return;
        };
        // The master keeps playing while the follower fades out to jump, so aim for
        // where its beat will be when the jump lands.
        let offset = self.offsets[follower];
        decks[follower].shift_in_time(wrap_half(error - offset) * grid.period);
    }
}
