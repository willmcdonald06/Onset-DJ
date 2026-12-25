// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which beat of the bar is the first, learned from examples.
//!
//! The approach follows Vande Veire & De Bie, "From raw audio to a seamless mix"
//! (EURASIP Journal on Audio, Speech, and Music Processing, 2018); the code is this
//! project's own.
//!
//! 1. **Each beat is described** by how its sound differs from the beats around it:
//!    its loudness against the next seven beats and the one before, its spectrum (in
//!    [`BANDS`] bands) against the next three and the one before, how strong its
//!    attacks are, and how much the harmony changes there. Music changes most on the
//!    first beat of a bar, and in a recognisable way.
//! 2. **A small trained model** ([`crate::downbeat_model`]: a neural network with one
//!    hidden layer, about 3,000 weights, trained by `tools/analyze/train_downbeat.py`
//!    on tracks whose bar lines a neural beat tracker found) says how likely each beat
//!    is to be the first, second, third or fourth of its bar.
//! 3. **The whole track votes.** For each of the four ways to place bar lines, the
//!    log-likelihoods of all beats are added; the most likely placement wins. One
//!    misjudged beat can't move the bar lines, only a consistent pattern can.
//!
//! Features are scaled per track (mean 0, spread 1), so how loud or bright a master
//! is doesn't matter, only how its beats differ.

use dj_engine::BeatGrid;

use crate::downbeat_model::{B1, B2, HIDDEN, MEAN, SCALE, W1, W2};
use crate::tempo::{BANDS, Onsets};

/// Values describing one beat; see the module docs.
pub const FEATURES: usize = 9 + 4 * BANDS + 3 + 2 + 3 + BANDS + 6;
/// Beats quieter than the track's loud end by more than this (dB) are left out: a
/// silent intro or a fade says nothing about bar lines.
const QUIET_DB: f32 = 20.0;

/// The beats of `grid` (beat numbers from its anchor) and their features, scaled per
/// track. Beats too near either end for their context, and quiet ones, are left out.
pub fn features(onsets: &Onsets, grid: &BeatGrid) -> Vec<(i64, [f32; FEATURES])> {
    let hops = onsets.bands.len();
    let (period, anchor) = (grid.period, grid.anchor);
    if hops == 0 || !(period.is_finite() && period > 0.0) {
        return Vec::new();
    }
    let first = (-anchor / period).ceil() as i64;
    let last = ((onsets.frame_of(hops as f64) - anchor) / period).floor() as i64 - 1;
    if last - first < 16 {
        return Vec::new();
    }
    let count = (last - first + 1) as usize;
    let at = |beat: i64| anchor + beat as f64 * period;
    // Each beat's loudness and band levels (dB), over the beat.
    let mut levels = vec![[0.0f32; BANDS + 1]; count];
    for (i, level) in levels.iter_mut().enumerate() {
        let beat = first + i as i64;
        let (a, b) = (
            onsets.hop_of(at(beat)).min(hops),
            onsets.hop_of(at(beat + 1)).min(hops),
        );
        let n = (b.max(a + 1) - a) as f32;
        let mut sum = [0.0f32; BANDS];
        for hop in &onsets.bands[a..b.max(a)] {
            for (s, v) in sum.iter_mut().zip(hop) {
                *s += v;
            }
        }
        let db = |e: f32| 10.0 * (e / n + 1e-10).log10();
        for (l, s) in level.iter_mut().zip(&sum) {
            *l = db(*s);
        }
        level[BANDS] = db(sum.iter().sum());
    }
    let mut loud: Vec<f32> = levels.iter().map(|l| l[BANDS]).collect();
    loud.sort_by(f32::total_cmp);
    let loud_end = loud[loud.len() * 95 / 100];
    let attack = |band: &[f32], frame: f64| -> f32 {
        let h = onsets.hop_of(frame);
        let window = &band[h.saturating_sub(2).min(band.len())..(h + 3).min(band.len())];
        (1.0 + window.iter().copied().fold(0.0, f32::max)).ln()
    };
    let mut rows = Vec::new();
    let mean_level = |from: usize, to: usize, k: usize| -> f32 {
        let (a, b) = (from.min(count), to.min(count));
        levels[a..b.max(a + 1).min(count)]
            .iter()
            .map(|l| l[k])
            .sum::<f32>()
            / (b.max(a + 1).min(count) - a).max(1) as f32
    };
    for i in 1..count.saturating_sub(8) {
        if levels[i][BANDS] < loud_end - QUIET_DB {
            continue;
        }
        let beat = first + i as i64;
        let mut f = [0.0f32; FEATURES];
        let l = |k: usize| levels[k][BANDS];
        for k in 1..=7 {
            f[k - 1] = l(i + k) - l(i);
        }
        f[7] = l(i) - l(i - 1);
        f[8] = l(i - 1) - l(i + 1);
        for band in 0..BANDS {
            let b = |k: usize| levels[k][band];
            f[9 + band] = b(i + 1) - b(i);
            f[9 + BANDS + band] = b(i + 2) - b(i);
            f[9 + 2 * BANDS + band] = b(i + 3) - b(i);
            f[9 + 3 * BANDS + band] = b(i) - b(i - 1);
        }
        let o = 9 + 4 * BANDS;
        f[o] = attack(&onsets.low, at(beat));
        f[o + 1] = attack(&onsets.mid, at(beat));
        f[o + 2] = attack(&onsets.high, at(beat));
        let hop = |b: i64| onsets.hop_of(at(b));
        f[o + 3] = onsets.chroma_change(hop(beat - 2), hop(beat), hop(beat + 2)) as f32;
        f[o + 4] = onsets.chroma_change(hop(beat - 4), hop(beat), hop(beat + 4)) as f32;
        // Longer context: the next 4, 8 and 16 beats against as many before.
        let o = o + 5;
        for (j, w) in [4usize, 8, 16].into_iter().enumerate() {
            f[o + j] = mean_level(i, i + w, BANDS) - mean_level(i.saturating_sub(w), i, BANDS);
        }
        let o = o + 3;
        for band in 0..BANDS {
            f[o + band] = mean_level(i, i + 4, band) - mean_level(i.saturating_sub(4), i, band);
        }
        // The drum pattern across the bar: kick and snare-range attacks on the next
        // three beats (a snare on the third beat is half-time, on the second and
        // fourth a backbeat).
        let o = o + BANDS;
        for k in 1..=3i64 {
            f[o + 2 * (k as usize - 1)] = attack(&onsets.low, at(beat + k));
            f[o + 2 * (k as usize - 1) + 1] = attack(&onsets.mid, at(beat + k));
        }
        rows.push((beat, f));
    }
    // Scale per track.
    if rows.len() > 1 {
        for k in 0..FEATURES {
            let n = rows.len() as f32;
            let mean = rows.iter().map(|r| r.1[k]).sum::<f32>() / n;
            let var = rows.iter().map(|r| (r.1[k] - mean).powi(2)).sum::<f32>() / n;
            let sd = var.sqrt().max(1e-6);
            for r in rows.iter_mut() {
                r.1[k] = (r.1[k] - mean) / sd;
            }
        }
    }
    rows
}

/// Log-likelihood of each place in the bar (first to fourth beat) for one beat.
fn log_probabilities(f: &[f32; FEATURES]) -> [f32; 4] {
    let mut x = [0.0f32; FEATURES];
    for (k, x) in x.iter_mut().enumerate() {
        *x = (f[k] - MEAN[k]) / SCALE[k];
    }
    let mut hidden = [0.0f32; HIDDEN];
    for (h, (w, b)) in hidden.iter_mut().zip(W1.iter().zip(&B1)) {
        *h = (b + w.iter().zip(&x).map(|(w, x)| w * x).sum::<f32>()).max(0.0);
    }
    let mut z = B2;
    for (z, w) in z.iter_mut().zip(&W2) {
        *z += w.iter().zip(&hidden).map(|(w, h)| w * h).sum::<f32>();
    }
    let max = z.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let log_sum = max + z.iter().map(|v| (v - max).exp()).sum::<f32>().ln();
    z.map(|v| v - log_sum)
}

/// Below this lead of the best placement over the next (log-likelihood per beat), the
/// model is unsure, and [`first_beat`] gives no answer. On the training tracks, the
/// few this low were as often wrong as right.
const MIN_MARGIN: f64 = 0.05;

/// Which beat (0 to 3, counted from `grid`'s anchor) the model is confident starts the
/// bars, if it is.
pub fn first_beat(onsets: &Onsets, grid: &BeatGrid) -> Option<usize> {
    let (votes, beats) = votes(onsets, grid)?;
    let mut order = [0usize, 1, 2, 3];
    order.sort_by(|&a, &b| votes[b].total_cmp(&votes[a]));
    let margin = (votes[order[0]] - votes[order[1]]) / beats as f64;
    (margin >= MIN_MARGIN).then_some(order[0])
}

/// For each of the four placements of bar lines (bar lines on beats `s`, `s + 4`, …
/// of `grid`), the summed log-likelihood of every beat's place in its bar, and how
/// many beats voted. `None` if there are too few beats to say.
pub fn votes(onsets: &Onsets, grid: &BeatGrid) -> Option<([f64; 4], usize)> {
    let rows = features(onsets, grid);
    if rows.len() < 32 {
        return None;
    }
    let mut votes = [0.0f64; 4];
    for (beat, f) in &rows {
        let p = log_probabilities(f);
        for (s, vote) in votes.iter_mut().enumerate() {
            let place = (beat - s as i64).rem_euclid(4) as usize;
            *vote += f64::from(p[place]);
        }
    }
    Some((votes, rows.len()))
}
