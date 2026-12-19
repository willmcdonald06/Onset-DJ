// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The touch layout's decks and mixer while the hands are on a controller: what is seen
//! on a screen and nowhere else, and the few things controllers have no buttons for.

use dj_engine::{DeckId, FxSnapshot};
use dj_ui::Align;

use super::deck_view::{DeckView, beats_label};
use super::layout::Area;
use super::mixer_view::{MAIN_METER, MixerView};
use super::painter::Painter;
use super::theme::*;
use super::touch::TouchAction;
use super::touch_layout::TouchAreas;
use super::touch_view::{DeckTools, Header, PAD_TOOLS, fx_ink};
use super::waves::deck_letter;
use super::{PadMode, Slider, UiAction};

/// What a phone's way to everything else shows of it.
#[derive(Debug, Clone, Copy)]
pub struct MenuButton {
    /// Seconds recorded so far, while recording.
    pub recording: Option<f64>,
    pub sound: bool,
}

/// The least height (logical pixels) of two rows of pads worth reading.
const PADS: f32 = 64.0;

impl Painter {
    pub fn controller_deck(&mut self, v: DeckView<'_>, tools: DeckTools<'_>, t: TouchAreas) {
        self.panel(v.area);
        let (inset, gap, header_h, row_h, size) = match t.phone {
            true => (5.0, 4.0, 32.0, 34.0, Header::Small),
            // A title worth reading comes before the size of the figures.
            false if v.area.width < self.px(520.0) => (8.0, 6.0, 50.0, 44.0, Header::Large),
            false => (8.0, 6.0, 58.0, 44.0, Header::Huge),
        };
        let gap = self.px(gap);
        let inner = v.area.inset(self.px(inset));
        let (header, rest) = inner.split_top(self.px(header_h), gap);
        self.touch_header(&v, header, size);
        let (rest, row) = rest.split_bottom(self.px(row_h), gap);
        // The pads show what they play, whose names are nowhere else.
        let wanted = rest.height * 0.62;
        let pads = wanted >= self.px(PADS);
        self.controller_row(&v, &tools, row, pads);
        let rest = match pads {
            true => {
                let (rest, pads) = rest.split_bottom(wanted, gap);
                self.touch_pads(&v, pads);
                rest
            }
            false => rest,
        };
        self.overview(v.deck, rest, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(&v, rest);
    }

    /// A deck beside nothing but waveforms: what it plays and how far it has got. The menu
    /// is at the end of one, the beat FX at the other's, and both open the menu.
    pub fn bare_deck(&mut self, v: DeckView<'_>, fx: &FxSnapshot, menu: MenuButton) {
        self.panel(v.area);
        let gap = self.px(6.0);
        let inner = v.area.inset_x(gap);
        let inset = self.px(2.0);
        let inner = Area::new(
            inner.x,
            inner.y + inset,
            inner.width,
            inner.height - 2.0 * inset,
        );
        let (button, rest) = inner.split_right(self.px(86.0), gap);
        let open = UiAction::Touch(TouchAction::Menu);
        match (v.deck.is_left(), menu.recording, menu.sound) {
            (true, _, false) => self.button(button, "NO AUDIO", true, th().danger, open),
            (true, Some(seconds), _) => {
                let label = crate::recorder::clock(seconds);
                self.button(button, &label, true, th().danger, open);
            }
            (true, None, true) => self.button(button, "MENU", false, th().text, open),
            (false, ..) => {
                let label = format!("{} {}", fx.kind.label(), beats_label(fx.beats));
                self.button(button, &label, fx.on, fx_ink(fx), open);
            }
        }
        let (header, overview) = rest.split_left(rest.width * 0.55, gap);
        self.touch_header(&v, header, Header::Small);
        self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(&v, overview);
    }

    /// What the pads do and how the deck plays.
    fn controller_row(&mut self, v: &DeckView<'_>, tools: &DeckTools<'_>, area: Area, pads: bool) {
        let (d, deck) = (v.d, v.deck);
        let color = th().decks[deck.index()];
        let gap = self.px(5.0);
        let (level, area) = match v.pads.mode {
            PadMode::Sampler => area.split_right(self.px(40.0), gap),
            _ => (super::layout::NONE, area),
        };
        let [mode, beats, sync, key, slip, reverse, edit] =
            area.shares([1.3, 1.3, 1.2, 0.9, 0.9, 0.9, 1.2], gap);
        let at = PAD_TOOLS.iter().position(|(_, m)| *m == v.pads.mode);
        let at = at.unwrap_or(0);
        let (_, next) = PAD_TOOLS[(at + 1) % PAD_TOOLS.len()];
        let change = UiAction::PadMode(deck, next);
        self.tinted_button(mode, PAD_TOOLS[at].0, false, color, change);
        // Waiting for the other end of the loop.
        let label = match d.loop_in.is_some() && !d.loop_active {
            true => "IN SET".to_string(),
            false => Self::loop_label(v),
        };
        let auto = UiAction::AutoLoop(deck);
        self.button(beats, &label, d.loop_active, th().loops, auto);
        let label = match d.sync_master && d.sync_lock {
            true => "MASTER",
            false => "SYNC",
        };
        self.button(sync, label, d.sync_lock, color, UiAction::Sync(deck));
        self.key_button(v, key);
        self.deck_modes(v, [slip, reverse]);
        match v.pads.mode {
            PadMode::Sampler => {
                let label = match v.pads.mode_armed {
                    true => "PAD?",
                    false => "MODE",
                };
                let arm = UiAction::SamplerModeArm(deck);
                self.tinted_button(edit, label, v.pads.mode_armed, th().cue, arm);
                let value = v.sampler.level;
                self.small_knob(level, value, th().text, Slider::SamplerLevel);
            }
            // There are cues to tap.
            PadMode::HotCue if pads => {
                let label = match tools.edit_armed {
                    true => "TAP A CUE",
                    false => "EDIT CUE",
                };
                let arm = UiAction::Touch(TouchAction::EditCue(deck));
                self.tinted_button(edit, label, tools.edit_armed, th().cue, arm);
            }
            _ => {}
        }
    }

    /// The levels, and SPLIT.
    pub fn controller_meters(&mut self, v: &MixerView<'_>) {
        self.panel(v.area);
        let gap = self.px(4.0);
        let inner = v.area.inset(self.px(6.0));
        let (meters, split) = inner.split_bottom(self.px(40.0).min(inner.height * 0.3), gap);
        let on = v.state.master.split_cue;
        self.button(split, "SPLIT", on, th().cue, UiAction::SplitCue);
        let levels = [Some(DeckId::A), None, Some(DeckId::B)];
        for (cell, deck) in meters.shares([1.0; 3], gap).into_iter().zip(levels) {
            let (label, level, ink) = match deck {
                Some(deck) => {
                    let i = deck.index();
                    (deck_letter(deck), v.meters[i], th().decks[i])
                }
                None => ("M", v.meters[MAIN_METER], th().soft_text),
            };
            let (name, bar) = cell.split_top(self.px(16.0), self.px(2.0));
            self.bold(name, label, 11.0, ink, Align::Center);
            let w = self.px(8.0).min(bar.width);
            let x = bar.centre_x() - w / 2.0;
            self.meter(Area::new(x, bar.y, w, bar.height), level);
        }
    }
}
