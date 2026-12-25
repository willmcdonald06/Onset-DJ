// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The mixer between the deck panels: a channel strip per deck (trim, EQ and filter
//! knobs; fader, meter and headphone cue), and the master section in the middle.

use dj_engine::{DECKS, DeckId, EngineSnapshot};
use dj_ui::Align;

use super::layout::Area;
use super::painter::Painter;
use super::theme::*;
use super::waves::deck_letter;
use super::{Slider, UiAction};

pub struct MixerView<'a> {
    pub area: Area,
    pub state: &'a EngineSnapshot,
    /// Smoothed meter levels: decks A to D, then main.
    pub meters: [f32; DECKS + 1],
    /// Four channels (C A · B D) rather than two.
    pub four: bool,
}

/// Where the main meter is in [`MixerView::meters`].
pub const MAIN_METER: usize = DECKS;

impl Painter {
    pub fn mixer(&mut self, v: MixerView<'_>) {
        if v.four {
            return self.mixer_four(v);
        }
        self.panel(v.area);
        let inner = self.crossfader_below(v.area.inset(self.px(8.0)), &v);
        let gap = self.px(6.0);
        let strip_w = self.px(102.0);
        let (a, rest) = inner.split_left(strip_w, gap);
        let (b, centre) = rest.split_right(strip_w, gap);
        self.channel_strip(DeckId::A, a, &v);
        self.channel_strip(DeckId::B, b, &v);
        self.master_section(centre, &v);
    }

    /// The crossfader along the bottom of `area`; returns what's left above it.
    fn crossfader_below(&mut self, area: Area, v: &MixerView<'_>) -> Area {
        if !v.state.master.crossfader_on {
            return area;
        }
        // Four slim strips on a short screen have no room to spare: there it only shows
        // while it's off centre, so it never silences a deck unseen.
        let cramped = v.four && area.height < self.px(240.0);
        if cramped && v.state.master.crossfader == 0.5 {
            return area;
        }
        let height = self.px(20.0);
        let (rest, row) = area.split_top(area.height - height - self.px(6.0), self.px(6.0));
        let (left, right) = match v.four {
            true => ("C A", "B D"),
            false => ("A", "B"),
        };
        let label_w = self.px(24.0);
        let (from, middle) = row.split_left(label_w, 0.0);
        let (to, slot) = middle.split_right(label_w, 0.0);
        self.bold(from, left, 9.0, th().soft_text, Align::Center);
        self.bold(to, right, 9.0, th().soft_text, Align::Center);
        let width = slot.width.min(self.px(200.0));
        self.horizontal_fader(
            Area::new(slot.centre_x() - width / 2.0, slot.y, width, slot.height),
            v.state.master.crossfader,
            th().text,
            Slider::Crossfader,
        );
        rest
    }

    fn channel_strip(&mut self, deck: DeckId, area: Area, v: &MixerView<'_>) {
        let ch = v.state.channel(deck);
        let color = th().decks[deck.index()];
        let gap = self.px(6.0);
        let knob_w = self.px(48.0);
        // Knobs on the outside, the fader towards the middle, like the deck panels.
        let (knobs, rest) = match deck.is_left() {
            true => area.split_left(knob_w, gap),
            false => area.split_right(knob_w, gap),
        };
        let knob_h = knobs.height / 5.0;
        let rows: [(&str, f32, bool, dj_ui::Color, Slider); 5] = [
            ("Trim", ch.trim, true, th().text, Slider::Trim(deck)),
            ("High", ch.eq[2], true, th().text, Slider::Eq(deck, 2)),
            ("Mid", ch.eq[1], true, th().text, Slider::Eq(deck, 1)),
            ("Low", ch.eq[0], true, th().text, Slider::Eq(deck, 0)),
            (
                "Filter",
                (ch.filter + 1.0) / 2.0,
                true,
                th().filter,
                Slider::Filter(deck),
            ),
        ];
        for (i, (label, value, centred, c, slider)) in rows.into_iter().enumerate() {
            let cell = Area::new(
                knobs.x,
                knobs.y + i as f32 * knob_h,
                knobs.width,
                knob_h - self.px(2.0),
            );
            self.knob(cell, label, value, centred, c, slider);
            // Trim, the EQ and the filter are three jobs: a hairline between them.
            if i == 0 || i == 3 {
                let w = knobs.width * 0.5;
                let y = (cell.bottom() + self.px(1.0)).round();
                self.fill(
                    Area::new(knobs.centre_x() - w / 2.0, y, w, self.px(1.0)),
                    th().line,
                );
            }
        }

        // Deck letter, fader and meter, headphone cue.
        let (letter, rest) = rest.split_top(self.px(14.0), self.px(4.0));
        self.bold(letter, deck_letter(deck), 11.0, color, Align::Center);
        let (column, cue) = rest.split_top(rest.height - self.px(30.0), self.px(6.0));
        let meter_w = self.px(4.0);
        let (meter, fader) = match deck.is_left() {
            true => column.split_right(meter_w, self.px(4.0)),
            false => column.split_left(meter_w, self.px(4.0)),
        };
        self.fader(
            fader,
            ch.fader,
            false,
            false,
            th().soft_text.with_alpha(0.45),
            Slider::Fader(deck),
        );
        self.meter(
            Area::new(
                meter.x,
                meter.y + self.px(8.0),
                meter.width,
                meter.height - self.px(16.0),
            ),
            v.meters[deck.index()],
        );
        self.cue_action(cue, ch.pfl, deck);
    }

    /// Four slim channel strips, C and A left of the master section, B and D right of
    /// it (as on a four-channel club mixer, with the outer decks outside).
    fn mixer_four(&mut self, v: MixerView<'_>) {
        self.panel(v.area);
        let inner = self.crossfader_below(v.area.inset(self.px(8.0)), &v);
        let gap = self.px(5.0);
        let master_w = self.px(64.0);
        let strip_w = (inner.width - master_w - 4.0 * gap) / 4.0;
        let (c, rest) = inner.split_left(strip_w, gap);
        let (a, rest) = rest.split_left(strip_w, gap);
        let (d, rest) = rest.split_right(strip_w, gap);
        let (b, centre) = rest.split_right(strip_w, gap);
        for (deck, area) in [
            (DeckId::C, c),
            (DeckId::A, a),
            (DeckId::B, b),
            (DeckId::D, d),
        ] {
            self.slim_strip(deck, area, &v);
        }
        self.master_section(centre, &v);
    }

    /// A channel strip in one column: the deck letter, trim, EQ and filter knobs, then
    /// the fader beside its meter and the headphone cue.
    fn slim_strip(&mut self, deck: DeckId, area: Area, v: &MixerView<'_>) {
        let ch = v.state.channel(deck);
        let color = th().decks[deck.index()];
        // A faint well behind each strip keeps four columns of knobs apart.
        self.well(area);
        let area = area.inset(self.px(3.0));
        let (letter, rest) = area.split_top(self.px(14.0), self.px(2.0));
        self.bold(letter, deck_letter(deck), 11.0, color, Align::Center);
        let (column, cue) = rest.split_top(rest.height - self.px(24.0), self.px(4.0));
        let fader_min = self.px(90.0);
        let knob_h = ((column.height - fader_min) / 5.0).clamp(self.px(26.0), self.px(46.0));
        let rows: [(&str, f32, dj_ui::Color, Slider); 5] = [
            ("Trim", ch.trim, th().text, Slider::Trim(deck)),
            ("High", ch.eq[2], th().text, Slider::Eq(deck, 2)),
            ("Mid", ch.eq[1], th().text, Slider::Eq(deck, 1)),
            ("Low", ch.eq[0], th().text, Slider::Eq(deck, 0)),
            (
                "Filter",
                (ch.filter + 1.0) / 2.0,
                th().filter,
                Slider::Filter(deck),
            ),
        ];
        let mut rest = column;
        for (label, value, c, slider) in rows {
            let (cell, below) = rest.split_top(knob_h, 0.0);
            self.knob(
                Area::new(cell.x, cell.y, cell.width, cell.height - self.px(2.0)),
                label,
                value,
                true,
                c,
                slider,
            );
            rest = below;
        }
        let rest = Area::new(
            rest.x,
            rest.y + self.px(4.0),
            rest.width,
            (rest.height - self.px(4.0)).max(0.0),
        );
        let meter_w = self.px(5.0);
        let fader_w = (rest.width - meter_w - self.px(6.0)).min(self.px(30.0));
        let pair = Area::new(
            rest.centre_x() - (fader_w + meter_w + self.px(4.0)) / 2.0,
            rest.y,
            fader_w + meter_w + self.px(4.0),
            rest.height,
        );
        let (fader, meter) = pair.split_left(fader_w, self.px(4.0));
        self.fader(
            fader,
            ch.fader,
            false,
            false,
            th().soft_text.with_alpha(0.45),
            Slider::Fader(deck),
        );
        self.meter(
            Area::new(
                meter.x,
                meter.y + self.px(6.0),
                meter.width,
                (meter.height - self.px(12.0)).max(0.0),
            ),
            v.meters[deck.index()],
        );
        self.cue_action(cue, ch.pfl, deck);
    }

    /// Main and headphone levels, the headphone cue/main blend, split cue and the main
    /// meter.
    fn master_section(&mut self, area: Area, v: &MixerView<'_>) {
        let m = &v.state.master;
        let (label, rest) = area.split_top(self.px(14.0), self.px(4.0));
        self.bold(label, "Main", 9.5, th().soft_text, Align::Center);
        // A little smaller where three of them and the rest wouldn't fit.
        let knob_h = ((rest.height - self.px(94.0)) / 3.0).clamp(self.px(38.0), self.px(46.0));
        let (main, rest) = rest.split_top(knob_h, self.px(4.0));
        self.knob(main, "Level", m.main_level, false, th().text, Slider::Main);
        let meter_h = (rest.height - 3.0 * knob_h - self.px(56.0)).max(self.px(20.0));
        let (meter, rest) = rest.split_top(meter_h, self.px(6.0));
        let w = self.px(6.0);
        self.meter(
            Area::new(meter.centre_x() - w / 2.0, meter.y, w, meter.height),
            v.meters[MAIN_METER],
        );
        let (heading, rest) = rest.split_top(self.px(12.0), self.px(2.0));
        self.bold(heading, "Phones", 9.5, th().soft_text, Align::Center);
        let (phones, rest) = rest.split_top(knob_h, self.px(4.0));
        self.knob(
            phones,
            "Level",
            m.phones_level,
            false,
            th().text,
            Slider::Phones,
        );
        let (mix, rest) = rest.split_top(knob_h, self.px(6.0));
        self.knob(mix, "Cue mix", m.cue_mix, false, th().cue, Slider::CueMix);
        let (split, _) = rest.split_top(self.px(22.0), 0.0);
        self.tiered(self.quiet_tier(), |p| {
            p.button(split, "Split", m.split_cue, th().cue, UiAction::SplitCue)
        });
    }

    /// A channel's headphone cue: a text action, lit in the cue colour.
    fn cue_action(&mut self, area: Area, on: bool, deck: DeckId) {
        self.tiered(self.quiet_tier(), |p| {
            p.button(area, "Cue", on, th().cue, UiAction::Pfl(deck))
        });
    }
}
