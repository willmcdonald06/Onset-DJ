// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where everything goes when it is played with fingers ([`DisplayMode::Touch`]).
//!
//! ```text
//! ┌──────────────────────── top bar ────────────────────────┐
//! │ deck A waveform (full width)                            │
//! │ transients                                              │
//! │ deck B waveform (full width)                            │
//! ├──────────────── beat FX (when asked for) ───────────────┤
//! │ deck A            │   mixer   │            deck B       │
//! │                   │           │                         │
//! └───────────────────┴───────────┴─────────────────────────┘
//! ```
//!
//! The library takes the place of the decks and mixer, under a strip per deck with the
//! track and its transport. A phone has the waveforms running downwards between the faders,
//! the decks at its sides, where the thumbs are, and what doesn't fit (EQ, FX, main and
//! headphone levels) among the deck's tools:
//!
//! ```text
//! ┌──────────────────────── top bar ────────────────────────┐
//! │ deck A           │fader│ wave │ wave │fader│     deck B │
//! │                  │  A  │  A   │  B   │  B  │            │
//! │                  ├─────┴──────┴──────┴─────┤            │
//! └──────────────────┴─────── crossfader ──────┴────────────┘
//! ```
//!
//! Playing on a controller, the waveforms take the room of the controls it has: the beat
//! FX, whose names no controller shows, are always there, the decks are indicators and
//! what it has no buttons for, and the mixer is meters. On a phone that is a menu, and there
//! is nothing else but a strip for each deck, like the screen of a CDJ.

use dj_ui::FrameSize;

use super::layout::{Area, Layout, NONE};
use crate::settings::DisplayMode;

/// What the user has opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Opened {
    pub library: bool,
    pub fx: bool,
    /// The controls are on a controller.
    pub controller: bool,
    /// A phone's menu over that.
    pub menu: bool,
}

/// What the touch layout has besides the others.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchAreas {
    /// A short screen: a phone, or a tablet with its keyboard up.
    pub phone: bool,
    pub library: bool,
    pub controller: bool,
    /// The waveforms run downwards.
    pub vertical: bool,
    /// Waveforms and a strip for each deck, without a top bar.
    pub bare: bool,
    /// The beat FX; zero-sized while closed.
    pub fx: Area,
}

/// The least height (logical pixels) that has room for a tablet's controls.
const TABLET: f32 = 560.0;
/// Less than this (a phone with its keyboard up) is for the search and its results.
const TINY: f32 = 260.0;
const GAP: f32 = 6.0;
const FX: f32 = 60.0;
/// Deck strips over the library.
const STRIP: f32 = 64.0;
const PHONE_STRIP: f32 = 42.0;
/// The controller view's.
const PHONE_FX: f32 = 46.0;
const METERS: f32 = 66.0;
const BARE_STRIP: f32 = 38.0;
/// A phone's faders, beside the waveforms, and the transients between those.
pub const PHONE_FADER: f32 = 44.0;
pub const PHONE_CROSSFADER: f32 = 44.0;
const PHONE_TRANSIENTS: f32 = 14.0;

pub fn layout(size: FrameSize, opened: Opened) -> Layout {
    let s = size.scale;
    let (width, height) = (size.width as f32, size.height as f32);
    let gap = GAP * s;
    let phone = height < TABLET * s;
    let tiny = height < TINY * s;
    let (top_h, wave_h, transients_h) = match (phone, tiny, opened.library) {
        (true, false, true) if opened.controller => (36.0, (height / s * 0.1).min(64.0), 12.0),
        (true, false, false) if opened.controller => (40.0, (height / s * 0.17).min(90.0), 14.0),
        (false, _, true) if opened.controller => (50.0, (height / s * 0.13).min(150.0), 28.0),
        (false, _, false) if opened.controller => (50.0, (height / s * 0.2).min(240.0), 32.0),
        (_, true, _) => (36.0, 14.0, 0.0),
        (true, false, true) => (36.0, 26.0, 8.0),
        (true, false, false) => (40.0, 42.0, 14.0),
        (false, _, true) => (50.0, (height / s * 0.09).clamp(56.0, 96.0), 26.0),
        // The FX take some of the waveforms' height, so the decks keep all of theirs.
        (false, _, false) if opened.fx => (50.0, (height / s * 0.1).clamp(64.0, 120.0), 26.0),
        (false, _, false) => (50.0, (height / s * 0.12).clamp(70.0, 140.0), 30.0),
    };
    let window = Area::new(0.0, 0.0, width, height);
    let (top_bar, rest) = window.split_top(top_h * s, 0.0);
    let (wave_a, rest) = rest.split_top(wave_h * s, 0.0);
    let (transients, rest) = rest.split_top(transients_h * s, 0.0);
    let (wave_b, rest) = rest.split_top(wave_h * s, gap);
    let mut rest = rest.inset_x(gap);
    rest.height = (rest.height - gap).max(0.0);

    let mut layout = Layout {
        mode: DisplayMode::Touch,
        width,
        height,
        top_bar,
        waveforms: [wave_a, wave_b, NONE, NONE],
        transients,
        decks: [NONE; dj_engine::DECKS],
        mixer: NONE,
        browser: NONE,
        fx: NONE,
        touch: Some(TouchAreas {
            phone,
            library: opened.library,
            controller: opened.controller,
            vertical: false,
            bare: false,
            fx: NONE,
        }),
    };
    if opened.library {
        if !tiny {
            let strip_h = match phone {
                true => PHONE_STRIP * s,
                false => STRIP * s,
            };
            let (strips, below) = rest.split_top(strip_h, gap);
            let (a, b) = strips.split_left((strips.width - gap) / 2.0, gap);
            layout.decks = [a, b, NONE, NONE];
            rest = below;
        }
        layout.browser = rest;
        return layout;
    }
    if phone && !tiny {
        match (opened.controller, opened.menu) {
            (true, false) => return bare(layout, s),
            (true, true) => {}
            (false, _) => return upright(layout, s),
        }
    }
    // A phone has the FX among the deck's tools.
    if opened.controller || (opened.fx && !phone) {
        let fx_h = match phone {
            true => PHONE_FX * s,
            false => FX * s,
        };
        let (fx, below) = rest.split_top(fx_h, gap);
        if let Some(touch) = &mut layout.touch {
            touch.fx = fx;
        }
        rest = below;
    }
    let mixer_w = match phone {
        _ if opened.controller => METERS * s,
        true => (width * 0.2).clamp(130.0 * s, 190.0 * s),
        false => (width * 0.27).clamp(296.0 * s, 360.0 * s),
    };
    let deck_w = (rest.width - mixer_w - 2.0 * gap) / 2.0;
    let (a, right) = rest.split_left(deck_w, gap);
    let (mixer, b) = right.split_left(mixer_w, gap);
    layout.decks = [a, b, NONE, NONE];
    layout.mixer = mixer;
    layout
}

/// Nothing but waveforms, and a strip for each deck.
fn bare(mut layout: Layout, s: f32) -> Layout {
    let window = Area::new(0.0, 0.0, layout.width, layout.height);
    let (a, rest) = window.split_top(BARE_STRIP * s, 0.0);
    let (waves, b) = rest.split_bottom(BARE_STRIP * s, 0.0);
    let wave_h = (waves.height - PHONE_TRANSIENTS * s) / 2.0;
    let (wave_a, rest) = waves.split_top(wave_h, 0.0);
    let (transients, wave_b) = rest.split_top(PHONE_TRANSIENTS * s, 0.0);
    layout.top_bar = NONE;
    layout.waveforms = [wave_a, wave_b, NONE, NONE];
    layout.transients = transients;
    layout.decks = [a, b, NONE, NONE];
    if let Some(touch) = &mut layout.touch {
        touch.bare = true;
    }
    layout
}

/// Waveforms down the middle, the controls at the sides.
fn upright(mut layout: Layout, s: f32) -> Layout {
    let gap = GAP * s;
    let below = layout.top_bar.bottom() + gap;
    let height = (layout.height - below - gap).max(0.0);
    let rest = Area::new(gap, below, layout.width - 2.0 * gap, height);
    let centre = (layout.width * 0.31).clamp(206.0 * s, 290.0 * s);
    let (a, right) = rest.split_left((rest.width - centre - 2.0 * gap) / 2.0, gap);
    let (mixer, b) = right.split_left(centre, gap);
    let (waves, _) = mixer.split_bottom(PHONE_CROSSFADER * s, gap);
    let waves = waves.inset_x(PHONE_FADER * s + gap);
    let wave_w = (waves.width - PHONE_TRANSIENTS * s) / 2.0;
    let (wave_a, rest) = waves.split_left(wave_w, 0.0);
    let (transients, wave_b) = rest.split_left(PHONE_TRANSIENTS * s, 0.0);
    layout.waveforms = [wave_a, wave_b, NONE, NONE];
    layout.transients = transients;
    layout.decks = [a, b, NONE, NONE];
    layout.mixer = mixer;
    if let Some(touch) = &mut layout.touch {
        touch.vertical = true;
    }
    layout
}

impl Area {
    /// Columns as wide as their share, with `gap` between them.
    pub fn shares<const N: usize>(&self, shares: [f32; N], gap: f32) -> [Area; N] {
        let whole: f32 = shares.iter().sum();
        let room = (self.width - gap * (N.saturating_sub(1)) as f32).max(0.0);
        let mut x = self.x;
        shares.map(|share| {
            let width = room * share / whole.max(f32::EPSILON);
            let area = Area::new(x, self.y, width, self.height);
            x += width + gap;
            area
        })
    }

    /// The top `height` less than all of this area, and the bottom `height` of it.
    pub fn split_bottom(&self, height: f32, gap: f32) -> (Self, Self) {
        let (rest, bottom) = self.split_top((self.height - height - gap).max(0.0), gap);
        (rest, bottom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Points: iPads from the mini to the 13-inch, then phones, less their insets.
    const TABLETS: [(u32, u32); 5] = [
        (1024, 748),
        (1133, 724),
        (1180, 800),
        (1194, 814),
        (1366, 1004),
    ];
    const PHONES: [(u32, u32); 3] = [(667, 375), (734, 369), (838, 409)];

    fn at((width, height): (u32, u32), scale: f32, opened: Opened) -> Layout {
        let size = FrameSize {
            width: (width as f32 * scale) as u32,
            height: (height as f32 * scale) as u32,
            scale,
        };
        layout(size, opened)
    }

    fn every() -> impl Iterator<Item = Opened> {
        (0..16).map(|i| Opened {
            library: i & 1 != 0,
            fx: i & 2 != 0,
            controller: i & 4 != 0,
            menu: i & 8 != 0,
        })
    }

    #[test]
    fn a_controller_makes_room_for_waveforms() {
        for size in TABLETS {
            for library in [false, true] {
                let wave = |controller| {
                    let opened = Opened {
                        library,
                        controller,
                        ..Opened::default()
                    };
                    at(size, 2.0, opened).waveforms[0].height
                };
                assert!(wave(true) > wave(false) * 1.2, "{size:?} {library}");
            }
        }
    }

    #[test]
    fn a_phone_is_all_waveforms_or_has_room_for_thumbs() {
        for size in PHONES {
            let opened = Opened {
                controller: true,
                ..Opened::default()
            };
            let l = at(size, 3.0, opened);
            assert_eq!(l.waveforms[0].width, l.width);
            let waves = l.waveforms[0].height + l.waveforms[1].height + l.transients.height;
            assert!(waves > l.height * 0.79, "{size:?}: {waves}");
            let l = at(size, 3.0, Opened::default());
            assert!(l.vertical());
            assert!(l.waveforms[0].height > l.height * 0.7);
            assert!(l.waveforms[0].width > 40.0 * 3.0, "{size:?}");
            assert!(l.decks[0].width > 200.0 * 3.0, "{size:?}");
        }
    }

    #[test]
    fn everything_fits_without_overlaps() {
        for size in TABLETS.into_iter().chain(PHONES) {
            for opened in every() {
                let l = at(size, 2.0, opened);
                let touch = l.touch.unwrap();
                let areas: Vec<Area> = [l.top_bar, l.waveforms[0], l.transients, l.waveforms[1]]
                    .into_iter()
                    .chain([touch.fx, l.decks[0], l.decks[1], l.browser])
                    // The waveforms are in the midst of a phone's.
                    .chain(Some(l.mixer).filter(|_| !touch.vertical))
                    .filter(|a| a.width > 0.0)
                    .collect();
                for (i, a) in areas.iter().enumerate() {
                    assert!(a.height > 0.0, "{size:?} {i}: {a:?}");
                    assert!(a.right() <= l.width + 0.1, "{size:?} {i}: {a:?}");
                    assert!(a.bottom() <= l.height + 0.1, "{size:?} {i}: {a:?}");
                    for b in &areas[i + 1..] {
                        let apart = a.right() <= b.x + 0.1
                            || b.right() <= a.x + 0.1
                            || a.bottom() <= b.y + 0.1
                            || b.bottom() <= a.y + 0.1;
                        assert!(apart, "{size:?}: {a:?} overlaps {b:?}");
                    }
                }
                if touch.vertical {
                    assert!(l.mixer.right() <= l.decks[1].x && l.decks[0].right() <= l.mixer.x);
                    continue;
                }
                // The waveforms span the window, one above the other.
                assert_eq!(l.waveforms[0].width, l.width);
                assert_eq!(l.waveforms[1].width, l.width);
                assert!(l.waveforms[0].bottom() <= l.waveforms[1].y);
            }
        }
    }

    #[test]
    fn short_screens_are_phones() {
        for size in TABLETS {
            assert!(!at(size, 2.0, Opened::default()).touch.unwrap().phone);
        }
        for size in PHONES {
            assert!(at(size, 3.0, Opened::default()).touch.unwrap().phone);
        }
        // With its keyboard up a phone still shows something to search.
        let opened = Opened {
            library: true,
            ..Opened::default()
        };
        let typing = at((734, 160), 3.0, opened);
        assert!(typing.browser.height > 80.0 * 3.0, "{:?}", typing.browser);
    }

    #[test]
    fn shares_fill_the_width() {
        let [a, b] = Area::new(10.0, 0.0, 100.0, 10.0).shares([1.0, 2.0], 10.0);
        assert_eq!((a.x, a.width), (10.0, 30.0));
        assert_eq!((b.x, b.right()), (50.0, 110.0));
    }
}
