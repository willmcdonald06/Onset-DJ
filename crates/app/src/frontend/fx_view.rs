// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The effects strip: one panel under the waveforms with the effect on or off, which
//! effect (a dropdown), its length, what it acts on, its level (a dial) and tempo. The
//! FX button in the top bar shows and hides it.

use dj_engine::{DeckId, FxControl, FxKind, FxSnapshot, FxTarget};
use dj_ui::{Align, Color};

use super::deck_view::beats_label;
use super::layout::{Area, Layout};
use super::look::text;
use super::painter::{Icon, Painter, Tier};
use super::theme::*;
use super::{Control, Slider, UiAction};

/// The colour the effects light in: echo's for those with tails, the filter's for
/// the rest.
pub(super) fn fx_color(fx: &FxSnapshot) -> Color {
    match fx.kind.has_tail() {
        true => th().echo,
        false => th().filter,
    }
}

/// Logical widths of the strip's parts.
const ON: f32 = 44.0;
const MENU: f32 = 112.0;
const ARROW: f32 = 22.0;
const BEATS: f32 = 40.0;
const DECK: f32 = 28.0;
const MAIN: f32 = 46.0;
const DIAL: f32 = 28.0;
const TAP: f32 = 38.0;
const BPM: f32 = 40.0;
const GAP: f32 = 18.0;
/// A line of the effects menu.
const MENU_LINE: f32 = 28.0;

/// The captions before the parts, in order: none before the effect.
const CAPTIONS: [&str; 4] = ["Beats", "Apply to", "Level", "Tempo"];

/// "ECHO" as "Echo": the engine's names are in capitals.
fn name(kind: FxKind) -> String {
    let lower = kind.label().to_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Painter {
    /// The strip in `area`. Returns the effect dropdown's button, which its menu
    /// opens under.
    pub fn fx_strip(&mut self, area: Area, fx: &FxSnapshot, decks: &[DeckId]) -> Area {
        self.panel(area);
        let inner = area.inset_x(self.px(10.0));
        let row_h = self.px(28.0).min(inner.height);
        let row = Area::new(
            inner.x,
            area.y + (area.height - row_h) / 2.0,
            inner.width,
            row_h,
        );
        let color = fx_color(fx);
        let gap = self.px(GAP);

        // The captions go when the window is too narrow for them.
        let caption_w = |p: &Painter, label: &str| p.px(label.len() as f32 * 5.4 + 8.0);
        let parts = [
            ON + MENU,
            BEATS + 2.0 * ARROW,
            DECK * decks.len() as f32 + MAIN,
            DIAL,
            TAP + BPM,
        ];
        let bare = self.px(parts.iter().sum::<f32>() + GAP * (parts.len() as f32 - 0.5));
        let captioned = bare + CAPTIONS.iter().map(|c| caption_w(self, c)).sum::<f32>();
        let captions = captioned <= row.width;
        let mut rest = row;
        let caption = |p: &mut Painter, rest: &mut Area, i: usize| {
            if captions {
                let label = CAPTIONS[i];
                let (cell, after) = rest.split_left(caption_w(p, label), 0.0);
                p.label(cell, label, text::LABEL, th().soft_text, Align::Left);
                *rest = after;
            }
        };

        // On, then which effect.
        let (on, after) = rest.split_left(self.px(ON), self.px(GAP / 2.0));
        let (menu, after) = after.split_left(self.px(MENU), gap);
        rest = after;
        self.tiered(Tier::Quiet, |p| {
            p.button(on, "On", fx.on, color, UiAction::Fx(FxControl::ToggleOn));
            p.dropdown(menu, &name(fx.kind), UiAction::FxMenu);
        });

        // Its length.
        caption(self, &mut rest, 0);
        let (group, after) = rest.split_left(self.px(BEATS + 2.0 * ARROW), gap);
        rest = after;
        self.segmented(group, |p| {
            let step = |n| UiAction::Fx(FxControl::StepBeats(n));
            let (shorter, r) = group.split_left(p.px(ARROW), 0.0);
            let (beats, longer) = r.split_left(p.px(BEATS), 0.0);
            p.icon_button(shorter, Icon::Left, false, th().text, step(-1));
            let label = beats_label(fx.beats);
            p.bold(
                beats,
                label,
                text::LABEL + 1.0,
                th().strong_text,
                Align::Center,
            );
            p.icon_button(longer, Icon::Right, false, th().text, step(1));
        });

        // What it acts on.
        caption(self, &mut rest, 1);
        let targets_w = self.px(DECK * decks.len() as f32 + MAIN);
        let (group, after) = rest.split_left(targets_w, gap);
        rest = after;
        self.segmented(group, |p| {
            let mut cells = group;
            let targets = decks
                .iter()
                .map(|&d| (d.letter(), FxTarget::Deck(d), p.px(DECK)))
                .chain([("Main", FxTarget::Main, p.px(MAIN))])
                .collect::<Vec<_>>();
            for (label, target, width) in targets {
                let (cell, after) = cells.split_left(width, 0.0);
                cells = after;
                let action = UiAction::Fx(FxControl::SetTarget(target));
                p.button(cell, label, fx.target == target, color, action);
            }
        });

        // Its level.
        caption(self, &mut rest, 2);
        let (dial, after) = rest.split_left(self.px(DIAL), gap);
        rest = after;
        self.small_knob(dial, fx.level, color, Slider::FxLevel);

        // Its tempo: TAP, and the tempo in use; once tapped, a click on the tempo goes
        // back to following the decks.
        caption(self, &mut rest, 3);
        let (group, _) = rest.split_left(self.px(TAP + BPM), 0.0);
        self.segmented(group, |p| {
            let (tap, bpm) = group.split_left(p.px(TAP), 0.0);
            p.button(
                tap,
                "Tap",
                fx.tapped,
                th().cue,
                UiAction::Fx(FxControl::Tap),
            );
            let ink = match fx.tapped {
                true => th().cue,
                false => th().text,
            };
            let tempo = format!("{:.0}", fx.bpm);
            p.label(bpm, tempo, text::LABEL + 1.0, ink, Align::Center);
            if fx.tapped {
                p.hit(bpm, Control::Button(UiAction::Fx(FxControl::AutoTempo)));
            }
        });
        menu
    }

    /// A dropdown's button: the choice at the left, a caret at the right.
    fn dropdown(&mut self, area: Area, label: &str, action: UiAction) {
        self.button(area, "", false, th().text, action);
        let inner = area.inset_x(self.px(12.0));
        let (caret, label_area) = inner.split_right(self.px(8.0), self.px(6.0));
        self.bold(
            label_area,
            label,
            text::LABEL + 1.0,
            th().strong_text,
            Align::Left,
        );
        self.icon(caret, Icon::Down, self.px(8.0), th().soft_text);
    }

    /// The effects menu, open under `button`: one line per effect, the chosen one
    /// ticked. A click outside it closes it.
    pub fn fx_menu(&mut self, layout: &Layout, button: Area, fx: &FxSnapshot) {
        self.popup(|p| {
            let screen = Area::new(0.0, 0.0, layout.width, layout.height);
            p.hit(screen, Control::Button(UiAction::FxMenu));
            let pad = p.px(4.0);
            let line = p.px(MENU_LINE);
            let height = line * FxKind::ALL.len() as f32 + pad * 2.0;
            let y = match button.bottom() + p.px(4.0) + height <= layout.height {
                true => button.bottom() + p.px(4.0),
                false => button.y - p.px(4.0) - height,
            };
            let column = Area::new(button.x, y, button.width.max(p.px(140.0)), height);
            p.menu_box(column);
            for (i, kind) in FxKind::ALL.into_iter().enumerate() {
                let row = Area::new(
                    column.x + pad,
                    column.y + pad + line * i as f32,
                    column.width - pad * 2.0,
                    line,
                );
                let hovered = p.hovered(row);
                if hovered {
                    p.rounded(row, p.px(4.0), th().selected_row);
                }
                let (tick, label) = row.inset_x(p.px(8.0)).split_left(p.px(14.0), p.px(4.0));
                let chosen = fx.kind == kind;
                if chosen {
                    p.icon(tick, Icon::Check, p.px(10.0), fx_color(fx));
                }
                let ink = match chosen || hovered {
                    true => th().strong_text,
                    false => th().text,
                };
                p.label(label, name(kind), text::BODY, ink, Align::Left);
                p.hit(row, Control::Button(UiAction::FxPick(kind)));
            }
        });
    }
}
