// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! How controls look, for the mouse and for fingers. Surfaces are flat, edged with
//! hairlines; buttons have tight corners and small labels. A lit button glows in its
//! colour (a tinted body, a coloured edge and label) rather than filling with it; only
//! the hot cues that are set fill solid. CUE and PLAY are round, like a player's. A
//! deck's panel has a strip of its colour along the top, bright while it plays.

use dj_ui::{Align, Color, Rect, Shape};

use super::layout::Area;
use super::painter::{Icon, Painter};
use super::theme::*;
use super::{Control, UiAction};

/// Corner radius of buttons, pads and chips.
pub const CORNER: f32 = 3.0;

/// How far a lit button's body is tinted towards its colour; held, further.
const LIT_TINT: f32 = 0.16;
const HELD_TINT: f32 = 0.3;

/// What a round transport button shows.
#[derive(Debug, Clone, Copy)]
pub enum Face<'a> {
    Label(&'a str),
    Icon(Icon),
}

impl Painter {
    /// A button's body, returning the colour its label is drawn in.
    pub(super) fn flat_button_body(
        &mut self,
        area: Area,
        on: bool,
        color: Color,
        held: bool,
    ) -> Color {
        let rect = Rect::new(area.x, area.y, area.width, area.height, th().button_bottom)
            .rounded(self.px(CORNER));
        let edge = self.px(1.0);
        match (on, held) {
            (false, false) => {
                self.push(rect);
                self.push(rect.stroke(edge).recolor(th().line));
                th().soft_text
            }
            (false, true) => {
                self.push(rect.recolor(th().button_held));
                th().strong_text
            }
            (true, held) => {
                let tint = match held {
                    true => HELD_TINT,
                    false => LIT_TINT,
                };
                let ink = readable(color);
                self.push(rect.recolor(mix(th().button_bottom, color, tint)));
                self.push(rect.stroke(edge).recolor(ink));
                ink
            }
        }
    }

    /// A button's label size: small, and smaller still if it would not fit.
    pub(super) fn button_label_size(&self, area: Area, label: &str) -> f32 {
        let (share, smallest) = match self.touch {
            true => (0.3, 9.0),
            false => (0.34, 8.5),
        };
        let size = (area.height / self.px(1.0) * share).clamp(smallest, 11.0);
        let width = area.width / self.px(1.0) - 8.0;
        let fits = width / (label.chars().count().max(1) as f32 * 0.68);
        size.min(fits).max(7.0)
    }

    /// A button's icon size.
    pub(super) fn button_icon_size(&self, area: Area) -> f32 {
        (area.height.min(area.width) * 0.3).min(self.px(15.0))
    }

    /// CUE or PLAY: a disc centred in `area` (the whole of which can be hit), ringed in
    /// `color`, glowing with it when lit.
    pub fn round_button(
        &mut self,
        area: Area,
        face: Face<'_>,
        on: bool,
        color: Color,
        action: UiAction,
    ) {
        let held = self.pressed.contains(&action);
        let d = area.height.min(area.width);
        let disc = Area::new(
            area.centre_x() - d / 2.0,
            area.y + (area.height - d) / 2.0,
            d,
            d,
        );
        let ring = self.px(2.0);
        let whole = |c: Color, thickness: f32| {
            Rect::new(disc.x, disc.y, d, d, c).shape(Shape::Arc {
                thickness,
                start: 0.0,
                end: 2.0 * std::f32::consts::PI,
            })
        };
        let tint = match (on, held) {
            (_, true) => HELD_TINT + 0.1,
            (true, false) => HELD_TINT,
            (false, false) => 0.0,
        };
        let ink = readable(color);
        self.push(whole(mix(th().button_bottom, color, tint), d));
        let edge = match on {
            true => ink,
            false => mix(th().line, ink, 0.55),
        };
        self.push(whole(edge, ring));
        match face {
            Face::Label(label) => {
                let size = (d / self.px(1.0) * 0.24).clamp(8.0, 11.0);
                self.bold(disc, label, size, ink, Align::Center);
            }
            Face::Icon(icon) => {
                let size = d * 0.3;
                // A play triangle looks centred a little right of the middle.
                let nudge = match icon {
                    Icon::Play => size * 0.08,
                    _ => 0.0,
                };
                let at = Area::new(disc.x + nudge, disc.y, d, d);
                self.icon(at, icon, size, ink);
            }
        }
        self.hit(area, Control::Button(action));
    }

    /// A hot cue pad: dark and numbered in its corner when empty; filled
    /// with the cue's colour, and named, when set.
    pub(super) fn hot_cue_pad(
        &mut self,
        pad: Area,
        number: &str,
        name: &str,
        set: bool,
        color: Color,
        action: UiAction,
    ) {
        let held = self.pressed.contains(&action);
        let r = self.px(CORNER);
        let rect = Rect::new(pad.x, pad.y, pad.width, pad.height, th().well).rounded(r);
        let (ink, number_ink) = match (set, held) {
            (true, held) => {
                let fill = match held {
                    true => darker(color, 0.6),
                    false => darker(color, 0.75),
                };
                self.push(rect.recolor(fill));
                (ink_on(fill), ink_on(fill))
            }
            (false, held) => {
                let body = match held {
                    true => th().button_held,
                    false => th().well,
                };
                self.push(rect.recolor(body));
                self.push(rect.stroke(self.px(1.0)).recolor(th().line));
                // A short bar in the slot's colour says what colour it will be.
                let bar = Area::new(
                    pad.x + self.px(8.0),
                    pad.bottom() - self.px(8.0),
                    self.px(14.0),
                    self.px(2.0),
                );
                self.rounded(bar, self.px(1.0), color.with_alpha(0.7));
                (th().text, th().soft_text)
            }
        };
        let inner = pad.inset(self.px(7.0));
        let (top, rest) = inner.split_top(self.px(14.0), self.px(2.0));
        self.bold(top, number, 10.0, number_ink, Align::Left);
        if set && !name.is_empty() {
            self.bold(rest, name, 11.0, ink, Align::Left);
        }
        self.hit(pad, Control::Button(action));
    }

    /// One item of a segmented control (a row of choices sharing one well): the chosen
    /// one raised and underlined in `color`.
    pub(super) fn segment(
        &mut self,
        area: Area,
        label: &str,
        chosen: bool,
        color: Color,
        action: UiAction,
    ) {
        let ink = match chosen {
            true => {
                let inset = self.px(2.0);
                let raised = area.inset(inset);
                self.rounded(raised, self.px(CORNER - 1.0), th().button_top);
                let line = self.px(2.0);
                let under = Area::new(
                    raised.x + self.px(6.0),
                    raised.bottom() - line,
                    raised.width - self.px(12.0),
                    line,
                );
                self.fill(under, color);
                th().strong_text
            }
            false => th().soft_text,
        };
        let size = self.button_label_size(area, label).min(10.5);
        self.bold(area, label, size, ink, Align::Center);
        self.hit(area, Control::Button(action));
    }

    /// The well a segmented control's items sit in.
    pub(super) fn segments_well(&mut self, area: Area) {
        let rect =
            Rect::new(area.x, area.y, area.width, area.height, th().well).rounded(self.px(CORNER));
        self.push(rect);
        self.push(rect.stroke(self.px(1.0)).recolor(th().line));
    }

    /// A small tag (the key): its colour as text on a tint of it.
    pub(super) fn chip(&mut self, area: Area, text: &str, color: Color, size: f32) {
        let rect =
            Rect::new(area.x, area.y, area.width, area.height, th().well).rounded(self.px(CORNER));
        self.push(rect.recolor(mix(th().well, color, 0.22)));
        self.bold(area, text, size, readable(color), Align::Center);
    }

    /// A panel: a flat surface with a hairline edge.
    pub fn flat_panel(&mut self, area: Area) {
        let rect = Rect::new(area.x, area.y, area.width, area.height, th().panel)
            .rounded(self.px(CORNER + 1.0));
        self.push(rect);
        self.push(rect.stroke(self.px(1.0)).recolor(th().line));
    }

    /// A deck's panel, with its colour along the top: bright while it plays.
    pub fn deck_frame(&mut self, area: Area, color: Color, playing: bool) {
        self.flat_panel(area);
        let alpha = match playing {
            true => 1.0,
            false => 0.28,
        };
        let inset = self.px(CORNER + 1.0);
        let strip = Area::new(
            area.x + inset,
            area.y,
            area.width - 2.0 * inset,
            self.px(2.0),
        );
        self.fill(strip, color.with_alpha(alpha));
    }

    /// A knob's cap in the square `cap`: a flat disc with a hairline edge and a
    /// pointer from near the middle to the rim at `angle` (radians from twelve
    /// o'clock).
    pub(super) fn knob_cap(&mut self, cap: Area, angle: f32) {
        let d = cap.width;
        let disc = |c: Color, thickness: f32, start: f32, end: f32| {
            Rect::new(cap.x, cap.y, d, d, c).shape(Shape::Arc {
                thickness,
                start,
                end,
            })
        };
        let whole = 2.0 * std::f32::consts::PI;
        self.push(disc(th().button_top, d, 0.0, whole));
        self.push(disc(th().line, self.px(1.0), 0.0, whole));
        // An arc a few degrees wide and most of the radius deep is a radial line.
        let width = (self.px(2.0) / (d / 2.0)).max(0.08);
        let reach = d * 0.32;
        self.push(disc(
            th().strong_text,
            reach,
            angle - width / 2.0,
            angle + width / 2.0,
        ));
    }

    /// A fader's cap: flat and edged, with a bright line across its middle (along it,
    /// for a horizontal fader).
    pub(super) fn fader_cap(&mut self, cap: Area, horizontal: bool) {
        let rect =
            Rect::new(cap.x, cap.y, cap.width, cap.height, th().fader_bottom).rounded(self.px(2.0));
        self.push(rect);
        self.push(rect.stroke(self.px(1.0)).recolor(th().fader_top));
        let t = self.px(2.0);
        let line = match horizontal {
            true => Area::new(
                cap.centre_x() - t / 2.0,
                cap.y + self.px(3.0),
                t,
                cap.height - self.px(6.0),
            ),
            false => Area::new(
                cap.x + self.px(3.0),
                cap.y + cap.height / 2.0 - t / 2.0,
                cap.width - self.px(6.0),
                t,
            ),
        };
        self.fill(line, th().strong_text);
    }
}

trait Recolor {
    fn recolor(self, color: Color) -> Self;
}

impl Recolor for Rect {
    fn recolor(mut self, color: Color) -> Self {
        self.color = color;
        self.bottom = None;
        self
    }
}
