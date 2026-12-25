// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shapes everything is drawn with, beside the theme's colours: corner radii, the
//! spacing scale and the type scale. Sizes are logical pixels
//! (see [`super::painter::Painter::px`]).

/// Spacing scale, on a 4 px grid.
pub mod space {
    /// Between controls in a row.
    pub const GAP: f32 = 4.0;
    /// Between rows of controls.
    pub const ROW: f32 = 6.0;
    /// Inside a panel, to its edge.
    pub const INSET: f32 = 8.0;
}

/// Type scale.
pub mod text {
    /// Captions under knobs, column headers, units.
    pub const CAPTION: f32 = 8.5;
    /// Button labels and small values.
    pub const LABEL: f32 = 10.0;
    /// Body text: list rows, menus.
    pub const BODY: f32 = 11.5;
    /// Track titles.
    pub const TITLE: f32 = 14.0;
    /// Big figures: BPM, time.
    pub const FIGURE: f32 = 18.0;
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub name: &'static str,
    /// Buttons, pads, chips.
    pub control_radius: f32,
    /// Panels.
    pub panel_radius: f32,
    /// Wells and small marks.
    pub small_radius: f32,
    /// How much lighter the top of a button is than its bottom (0: flat).
    pub sheen: f32,
}

impl Look {
    /// Onset's look: between djay's softness and Traktor's flatness.
    pub const ONSET: Look = Look {
        name: "onset",
        control_radius: 3.5,
        panel_radius: 6.0,
        small_radius: 2.0,
        sheen: 0.03,
    };
}

/// The look the UI draws with.
pub fn look() -> Look {
    Look::ONSET
}
