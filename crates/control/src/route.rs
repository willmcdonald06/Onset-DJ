// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a message is for the learned mapping or the built-in one.

use crate::learn::{Learned, MidiInput, Target};

/// What the built-in mapping (code or a preset) says about a control.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuiltIn {
    /// What it does, if it can say.
    pub target: Option<Target>,
    /// This control only has the low bits of a precise (14-bit) one: that one.
    pub low_bits_of: Option<MidiInput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Learned,
    BuiltIn,
    /// For nobody.
    Drop,
}

/// Where a message from `input` goes. Learned controls win, except where they say the
/// same as the built-in mapping, which knows the controller better (both halves of its
/// precise faders, how its jog wheels count).
pub fn route(learned: &Learned, input: MidiInput, built_in: BuiltIn) -> Route {
    if let Some(target) = learned.target(input) {
        return match built_in.target == Some(target) {
            true => Route::BuiltIn,
            false => Route::Learned,
        };
    }
    // Both halves of a precise control go the same way. Learned controls read only the
    // high bits; the low ones alone would be read as a control near its bottom.
    let taken = built_in
        .low_bits_of
        .and_then(|high| learned.target(high))
        .is_some_and(|target| built_in.target != Some(target));
    match taken {
        true => Route::Drop,
        false => Route::BuiltIn,
    }
}
