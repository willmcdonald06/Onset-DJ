// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where everything goes, in physical pixels, for each [`DisplayMode`].
//!
//! Classic (the default):
//!
//! ```text
//! ┌──────────────────────── top bar ────────────────────────┐
//! │ deck A waveform (full width)                            │
//! │ transients: deck A spikes down, deck B spikes up         │
//! │ deck B waveform (full width)                            │
//! │ effects strip (when shown)                              │
//! ├───────────────┬─────────────────┬───────────────────────┤
//! │ deck A panel  │      mixer      │ deck B panel          │
//! ├───────────────┴─────────────────┴───────────────────────┤
//! │ browser                                                 │
//! └─────────────────────────────────────────────────────────┘
//! ```
//!
//! The effects strip can be hidden (the FX button in the top bar). Shown, it sits
//! under the waveforms in every layout but vertical, where it runs under the top bar.
//!
//! Vertical: deck A panel, then the two waveforms running top to bottom with the
//! transients between them, then deck B; the mixer sits beside the browser.
//!
//! Browse: slim full-width waveforms, a strip per deck (title, tempo, key, time,
//! overview) and a tall browser; no deck panels or mixer.
//!
//! Four decks (like Rekordbox's 4 Deck Horizontal):
//!
//! ```text
//! ┌──────────────────────── top bar ────────────────────────┐
//! │ deck A waveform (full width)                            │
//! │ deck B waveform                                         │
//! │ deck C waveform                                         │
//! │ deck D waveform                                         │
//! ├───────────────┬─────────────────┬───────────────────────┤
//! │ deck A        │  4-channel      │ deck B                │
//! ├───────────────┤  mixer          ├───────────────────────┤
//! │ deck C        │  (C A · B D)    │ deck D                │
//! ├───────────────┴─────────────────┴───────────────────────┤
//! │ browser                                                 │
//! └─────────────────────────────────────────────────────────┘
//! ```
//!
//! The two-deck layouts give decks C and D empty areas: they keep running, unseen.

use dj_engine::{DECKS, DeckId};
use dj_ui::FrameSize;

use super::touch_layout::{self, Opened, TouchAreas};
use crate::settings::DisplayMode;

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn centre_x(&self) -> f32 {
        self.x + self.width / 2.0
    }

    /// Shrunk by `by` on every side.
    pub fn inset(&self, by: f32) -> Self {
        Self::new(
            self.x + by,
            self.y + by,
            (self.width - 2.0 * by).max(0.0),
            (self.height - 2.0 * by).max(0.0),
        )
    }

    /// The top `height` of this area, and the rest below a `gap`.
    pub fn split_top(&self, height: f32, gap: f32) -> (Self, Self) {
        let height = height.min(self.height);
        let top = Self::new(self.x, self.y, self.width, height);
        let rest = Self::new(
            self.x,
            self.y + height + gap,
            self.width,
            (self.height - height - gap).max(0.0),
        );
        (top, rest)
    }

    /// The left `width` of this area, and the rest after a `gap`.
    pub fn split_left(&self, width: f32, gap: f32) -> (Self, Self) {
        let width = width.min(self.width);
        let left = Self::new(self.x, self.y, width, self.height);
        let rest = Self::new(
            self.x + width + gap,
            self.y,
            (self.width - width - gap).max(0.0),
            self.height,
        );
        (left, rest)
    }

    /// The right `width` of this area, and the rest before a `gap`.
    pub fn split_right(&self, width: f32, gap: f32) -> (Self, Self) {
        let width = width.min(self.width);
        let right = Self::new(self.right() - width, self.y, width, self.height);
        let rest = Self::new(
            self.x,
            self.y,
            (self.width - width - gap).max(0.0),
            self.height,
        );
        (right, rest)
    }

    /// `count` equal columns with `gap` between them.
    pub fn columns(&self, count: usize, gap: f32) -> impl Iterator<Item = Area> + use<> {
        let count = count.max(1);
        let width = (self.width - gap * (count - 1) as f32) / count as f32;
        let area = *self;
        (0..count).map(move |i| {
            Area::new(
                area.x + i as f32 * (width + gap),
                area.y,
                width,
                area.height,
            )
        })
    }
}

pub struct Layout {
    pub mode: DisplayMode,
    pub width: f32,
    pub height: f32,
    pub top_bar: Area,
    /// Scrolling waveforms: deck A above deck B, or left of it when vertical; with
    /// four decks, A to D top to bottom. Empty for decks the layout doesn't show.
    pub waveforms: [Area; DECKS],
    /// Between deck A's and B's waveforms: their transient markers. Empty with four
    /// decks.
    pub transients: Area,
    /// Deck panels: A left, B right (C under A, D under B). In browse mode, slim
    /// strips.
    pub decks: [Area; DECKS],
    /// Zero-sized in browse mode.
    pub mixer: Area,
    pub browser: Area,
    /// The effects strip; zero-sized when hidden, and with the touch layout, which has
    /// its own FX panel.
    pub fx: Area,
    /// The touch layout's own.
    pub touch: Option<TouchAreas>,
}

/// Logical heights.
const TOP_BAR: f32 = 34.0;
/// The effects strip.
pub const FX_STRIP: f32 = 44.0;
const TRANSIENTS: f32 = 40.0;
const DECK_PANEL: f32 = 262.0;
const MIXER_WIDTH: f32 = 292.0;
const GAP: f32 = 6.0;
/// Classic on a short screen (1024×600, say): the height it starts at, the slimmest
/// waveforms, and the browser they make room for.
const SHORT_SCREEN: f32 = 700.0;
const SHORT_WAVE: f32 = 52.0;
const SHORT_BROWSER: f32 = 160.0;
/// Browse mode: the deck strips and the slimmer waveforms and transient strip.
const DECK_STRIP: f32 = 96.0;
const BROWSE_WAVE: f32 = 64.0;
const BROWSE_TRANSIENTS: f32 = 26.0;
/// Vertical mode: the strip between the waveforms, and the narrowest deck panel
/// (beside the waveforms) before they give way.
const VERTICAL_TRANSIENTS: f32 = 30.0;
const VERTICAL_DECK_WIDTH: f32 = 482.0;
/// Four decks: the compact deck panels' height range, and the mixer's width.
const COMPACT_DECK: (f32, f32) = (112.0, 200.0);
const FOUR_MIXER_WIDTH: f32 = 372.0;
pub const NONE: Area = Area::new(0.0, 0.0, 0.0, 0.0);

impl Layout {
    /// `fx_strip`: whether the effects strip is shown.
    pub fn new(size: FrameSize, mode: DisplayMode, fx_strip: bool) -> Self {
        let s = size.scale;
        let width = size.width as f32;
        let height = size.height as f32;
        let gap = GAP * s;
        let window = Area::new(0.0, 0.0, width, height);
        let (top_bar, rest) = window.split_top(TOP_BAR * s, 0.0);
        // Takes the strip off the top of `rest`, inset like the panels, when it's shown.
        // The strip's height, with its gap.
        let fx_h = match fx_strip {
            true => FX_STRIP * s + gap,
            false => 0.0,
        };
        let take_fx = |rest: Area| match fx_strip {
            true => {
                let (strip, rest) = rest.split_top(FX_STRIP * s, gap);
                (strip.inset_x(gap), rest)
            }
            false => (NONE, rest),
        };
        let mut layout = Self {
            mode,
            width,
            height,
            top_bar,
            waveforms: [NONE; DECKS],
            transients: NONE,
            decks: [NONE; DECKS],
            mixer: Area::new(0.0, 0.0, 0.0, 0.0),
            browser: Area::new(0.0, 0.0, 0.0, 0.0),
            fx: NONE,
            touch: None,
        };
        match mode {
            DisplayMode::Touch => return touch_layout::layout(size, Opened::default()),
            DisplayMode::Classic => {
                // Waveforms grow with the window, within limits; the browser gets the
                // rest. On a short screen they give way to keep the browser usable.
                let transients_h = match height < SHORT_SCREEN * s {
                    true => BROWSE_TRANSIENTS * s,
                    false => TRANSIENTS * s,
                };
                let spare = rest.height
                    - transients_h
                    - DECK_PANEL * s
                    - 3.0 * gap
                    - SHORT_BROWSER * s
                    - fx_h;
                // The strip's height comes half from the waveforms, half from the
                // browser.
                let wave_h = (height * 0.125 - fx_h / 4.0)
                    .clamp(72.0 * s, 190.0 * s)
                    .min(spare / 2.0)
                    .max(SHORT_WAVE * s);
                let (wave_a, rest) = rest.split_top(wave_h, 0.0);
                let (transients, rest) = rest.split_top(transients_h, 0.0);
                let (wave_b, rest) = rest.split_top(wave_h, gap);
                let (fx, rest) = take_fx(rest);
                layout.fx = fx;
                let (decks_row, rest) = rest.inset_x(gap).split_top(DECK_PANEL * s, gap);
                layout.browser =
                    Area::new(rest.x, rest.y, rest.width, (rest.height - gap).max(0.0));
                let mixer_w = MIXER_WIDTH * s;
                let deck_w = (decks_row.width - mixer_w - 2.0 * gap) / 2.0;
                let (deck_a, rest) = decks_row.split_left(deck_w, gap);
                let (mixer, deck_b) = rest.split_left(mixer_w, gap);
                layout.waveforms = [wave_a, wave_b, NONE, NONE];
                layout.transients = transients;
                layout.decks = [deck_a, deck_b, NONE, NONE];
                layout.mixer = mixer;
            }
            DisplayMode::Vertical => {
                let rest = Area::new(rest.x, rest.y + gap, rest.width, rest.height - gap);
                let (fx, rest) = take_fx(rest);
                layout.fx = fx;
                let main_h = (rest.height * 0.56).max(DECK_PANEL * s);
                let (main, rest) = rest.inset_x(gap).split_top(main_h, gap);
                // The deck panels keep the width their controls need (as in the
                // classic layout); the waveforms get the rest, up to 40% of it.
                let waves_w = (main.width - 2.0 * gap - 2.0 * VERTICAL_DECK_WIDTH * s)
                    .clamp(220.0 * s, main.width * 0.4);
                let deck_w = (main.width - waves_w - 2.0 * gap) / 2.0;
                let (deck_a, rest_main) = main.split_left(deck_w, gap);
                let (waves, deck_b) = rest_main.split_left(waves_w, gap);
                let strip_w = VERTICAL_TRANSIENTS * s;
                let wave_w = (waves.width - strip_w) / 2.0;
                let (wave_a, waves) = waves.split_left(wave_w, 0.0);
                let (transients, wave_b) = waves.split_left(strip_w, 0.0);
                let bottom = Area::new(rest.x, rest.y, rest.width, (rest.height - gap).max(0.0));
                let (mixer, browser) = bottom.split_right(MIXER_WIDTH * s, gap);
                layout.waveforms = [wave_a, wave_b, NONE, NONE];
                layout.transients = transients;
                layout.decks = [deck_a, deck_b, NONE, NONE];
                layout.mixer = mixer;
                layout.browser = browser;
            }
            DisplayMode::Browse => {
                let (wave_a, rest) = rest.split_top(BROWSE_WAVE * s, 0.0);
                let (transients, rest) = rest.split_top(BROWSE_TRANSIENTS * s, 0.0);
                let (wave_b, rest) = rest.split_top(BROWSE_WAVE * s, gap);
                let (fx, rest) = take_fx(rest);
                layout.fx = fx;
                let (strips, rest) = rest.inset_x(gap).split_top(DECK_STRIP * s, gap);
                let mut columns = strips.columns(2, gap);
                let deck_a = columns.next().unwrap_or(strips);
                let deck_b = columns.next().unwrap_or(strips);
                layout.waveforms = [wave_a, wave_b, NONE, NONE];
                layout.transients = transients;
                layout.decks = [deck_a, deck_b, NONE, NONE];
                layout.mixer = Area::new(strips.centre_x(), strips.y, 0.0, 0.0);
                layout.browser =
                    Area::new(rest.x, rest.y, rest.width, (rest.height - gap).max(0.0));
            }
            DisplayMode::FourDeck => {
                let wave_h = (height * 0.065).clamp(34.0 * s, 120.0 * s);
                let line = s.round().max(1.0);
                let mut waves = [NONE; DECKS];
                let mut rest = rest;
                for (i, wave) in waves.iter_mut().enumerate() {
                    let gap = match i + 1 == DECKS {
                        true => gap,
                        false => line,
                    };
                    (*wave, rest) = rest.split_top(wave_h, gap);
                }
                let (fx, after) = take_fx(rest);
                layout.fx = fx;
                let rest = after;
                // The deck panels get what the browser (a quarter of the window) can
                // spare, within limits.
                // The effects strip comes out of the browser's share.
                let browser_h = (height * 0.25 - fx_h).max(160.0 * s);
                let rows_h = (rest.height - browser_h - 2.0 * gap).clamp(
                    2.0 * COMPACT_DECK.0 * s + gap,
                    2.0 * COMPACT_DECK.1 * s + gap,
                );
                let (rows, rest) = rest.inset_x(gap).split_top(rows_h, gap);
                layout.browser =
                    Area::new(rest.x, rest.y, rest.width, (rest.height - gap).max(0.0));
                let mixer_w = FOUR_MIXER_WIDTH * s;
                let deck_w = (rows.width - mixer_w - 2.0 * gap) / 2.0;
                let (left, rest) = rows.split_left(deck_w, gap);
                let (mixer, right) = rest.split_left(mixer_w, gap);
                let deck_h = (rows.height - gap) / 2.0;
                let (deck_a, deck_c) = left.split_top(deck_h, gap);
                let (deck_b, deck_d) = right.split_top(deck_h, gap);
                layout.waveforms = waves;
                layout.decks = [deck_a, deck_b, deck_c, deck_d];
                layout.mixer = mixer;
                // Bar lines stay within each waveform.
                layout.transients = Area::new(0.0, waves[0].y, 0.0, 0.0);
            }
        }
        layout
    }

    pub fn deck(&self, deck: DeckId) -> Area {
        self.decks[deck.index()]
    }

    pub fn waveform(&self, deck: DeckId) -> Area {
        self.waveforms[deck.index()]
    }

    /// Whether the waveforms run top to bottom.
    pub fn vertical(&self) -> bool {
        self.mode == DisplayMode::Vertical || self.touch.is_some_and(|t| t.vertical)
    }

    /// Whether the full deck panels and the mixer are shown.
    pub fn full_decks(&self) -> bool {
        self.mode != DisplayMode::Browse && !self.touch.is_some_and(|t| t.library)
    }

    /// Whether the deck panels are the four-deck layout's compact ones.
    pub fn compact(&self) -> bool {
        self.mode == DisplayMode::FourDeck
    }

    /// The decks this layout shows.
    pub fn shown(&self) -> &'static [DeckId] {
        match self.mode.deck_count() {
            4 => &DeckId::ALL,
            _ => &DeckId::PAIR,
        }
    }

    /// How much of the time zoomed to is shown: a phone's short lanes have less of it, so
    /// that beats don't run together.
    pub fn zoom_share(&self) -> f64 {
        match self.touch.is_some_and(|t| t.vertical) {
            true => 0.45,
            false => 1.0,
        }
    }

    /// Pixels along a waveform's time axis.
    pub fn wave_length(&self) -> f32 {
        match self.vertical() {
            true => self.waveforms[0].height,
            false => self.waveforms[0].width,
        }
    }
}

impl Area {
    /// Shrunk by `by` at the left and right.
    pub fn inset_x(&self, by: f32) -> Self {
        Self::new(
            self.x + by,
            self.y,
            (self.width - 2.0 * by).max(0.0),
            self.height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_fits_the_target_panel_without_overlaps() {
        let layout = Layout::new(
            FrameSize {
                width: 1280,
                height: 800,
                scale: 1.0,
            },
            DisplayMode::Classic,
            true,
        );
        let order = [
            layout.top_bar,
            layout.waveforms[0],
            layout.transients,
            layout.waveforms[1],
            layout.decks[0],
            layout.browser,
        ];
        for pair in order.windows(2) {
            assert!(pair[0].bottom() <= pair[1].y + 0.01, "{pair:?}");
        }
        assert!(layout.browser.bottom() <= 800.0);
        assert!(layout.browser.height > 200.0, "{:?}", layout.browser);
        assert!(layout.decks[0].right() < layout.mixer.x);
        assert!(layout.mixer.right() < layout.decks[1].x);
        assert!(layout.decks[1].right() <= 1280.0);
        // The waveforms span the window.
        assert_eq!(layout.waveforms[0].width, 1280.0);
    }

    #[test]
    fn every_mode_fits_without_overlaps() {
        for size in [(1280, 800), (1920, 1080), (1024, 600)] {
            // The touch layout is tested on its own.
            for (mode, fx_strip) in DisplayMode::ALL
                .into_iter()
                .flat_map(|mode| [(mode, true), (mode, false)])
            {
                if mode == DisplayMode::Touch {
                    continue;
                }
                let layout = Layout::new(
                    FrameSize {
                        width: size.0,
                        height: size.1,
                        scale: 1.0,
                    },
                    mode,
                    fx_strip,
                );
                let (w, h) = (size.0 as f32, size.1 as f32);
                let mut areas: Vec<Area> = layout
                    .shown()
                    .iter()
                    .flat_map(|&d| [layout.waveform(d), layout.deck(d)])
                    .chain([layout.browser])
                    .collect();
                if !layout.compact() {
                    areas.push(layout.transients);
                }
                if layout.full_decks() {
                    areas.push(layout.mixer);
                }
                assert_eq!(layout.fx.height > 0.0, fx_strip, "{mode:?}");
                if fx_strip {
                    areas.push(layout.fx);
                }
                for (i, a) in areas.iter().enumerate() {
                    assert!(
                        a.width > 0.0 && a.height > 0.0,
                        "{mode:?} {size:?} {i}: {a:?}"
                    );
                    assert!(
                        a.right() <= w + 0.01 && a.bottom() <= h + 0.01,
                        "{mode:?} {a:?}"
                    );
                    assert!(a.y >= layout.top_bar.bottom() - 0.01, "{mode:?} {a:?}");
                    for b in &areas[i + 1..] {
                        let apart = a.right() <= b.x + 0.01
                            || b.right() <= a.x + 0.01
                            || a.bottom() <= b.y + 0.01
                            || b.bottom() <= a.y + 0.01;
                        assert!(apart, "{mode:?} {size:?}: {a:?} overlaps {b:?}");
                    }
                }
                // On a short screen the effects strip, when shown, costs the browser
                // a few rows; hiding it gives them back.
                let least = match fx_strip && size.1 < 700 {
                    true => 95.0,
                    false => 150.0,
                };
                assert!(
                    layout.browser.height > least,
                    "{mode:?} {size:?} {}",
                    layout.browser.height
                );
            }
        }
    }

    #[test]
    fn four_decks_stack_waveforms_and_pair_panels_around_the_mixer() {
        let layout = Layout::new(
            FrameSize {
                width: 1280,
                height: 800,
                scale: 1.0,
            },
            DisplayMode::FourDeck,
            true,
        );
        for pair in layout.waveforms.windows(2) {
            assert!(pair[0].bottom() <= pair[1].y + 0.01, "{pair:?}");
            assert_eq!(pair[1].width, 1280.0);
        }
        let [a, b, c, d] = layout.decks;
        assert!(a.bottom() <= c.y && b.bottom() <= d.y);
        assert!(a.right() < layout.mixer.x && layout.mixer.right() < b.x);
        assert!(a.height >= 150.0, "{a:?}");
        // The effects strip comes out of the browser, down to its least.
        assert!(layout.browser.height >= 160.0, "{:?}", layout.browser);
        let hidden = Layout::new(
            FrameSize {
                width: 1280,
                height: 800,
                scale: 1.0,
            },
            DisplayMode::FourDeck,
            false,
        );
        assert!(hidden.browser.height >= 200.0, "{:?}", hidden.browser);
        assert_eq!(hidden.fx, NONE);

        // The two-deck layouts hide C and D.
        let classic = Layout::new(
            FrameSize {
                width: 1280,
                height: 800,
                scale: 1.0,
            },
            DisplayMode::Classic,
            true,
        );
        assert_eq!(classic.shown(), &DeckId::PAIR);
        assert!(!classic.deck(DeckId::C).contains(0.0, 0.0));
    }

    #[test]
    fn columns_split_evenly() {
        let cols: Vec<Area> = Area::new(0.0, 0.0, 100.0, 10.0).columns(4, 4.0).collect();
        assert_eq!(cols.len(), 4);
        assert_eq!(cols[0].width, 22.0);
        assert_eq!(cols[3].right(), 100.0);
    }
}
