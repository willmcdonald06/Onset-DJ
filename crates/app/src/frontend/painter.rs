// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Builds the scene: primitives and the widgets everything else is drawn with. Sizes
//! are given in logical pixels and scaled with [`Painter::px`].

use std::f32::consts::PI;

use dj_engine::{DECKS, HOT_CUES};
use dj_library::CueLabel;
use dj_ui::{Align, Color, Rect, Scene, Shape, Text};

use super::layout::Area;
use super::look::{look, text};
use super::theme::*;
use super::{Control, Drag, Hit, Slider, UiAction};

/// Knobs turn through 270°, from seven o'clock to five o'clock.
const KNOB_SWEEP: f32 = 1.5 * PI;

pub struct Painter {
    /// Each deck's hot cue names and colours.
    pub cue_labels: [[CueLabel; HOT_CUES]; DECKS],
    pub scene: Scene,
    scale: f32,
    /// Clickable areas, topmost last.
    pub hits: Vec<Hit>,
    /// The buttons being held, drawn pressed.
    pub pressed: Vec<UiAction>,
    /// Drawing into the popup layer, over everything else.
    popup: bool,
    /// Drawing for fingers.
    pub touch: bool,
    /// How buttons draw their bodies just now.
    tier: Tier,
    /// In a segmented group: where the last segment ended, for the divider before the
    /// next.
    segment_right: Option<f32>,
    /// Where the mouse is: the area of the control it was over last frame, so a popup
    /// over a button hides its hover. Never set for fingers.
    pub hover: Option<Area>,
    /// Drawing a knob the mouse is over.
    knob_hover: bool,
}

/// The kinds of button, by how much they matter. Each has its own shape, so a deck
/// reads as a few clear groups rather than a grid of equal boxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// A small box: the top bar, the mixer, dialogs.
    Plain,
    /// A segment of a group drawn by [`Painter::segmented`]: no box of its own.
    Segment,
    /// A performance pad: a flat tile, lit with its colour along the top.
    Pad,
    /// A quiet button: a small well with a hairline edge, like a group of one. Lit,
    /// it takes the segment's tint. Everything clickable has a shape; bare text is
    /// always a label.
    Quiet,
    /// A tab in a tab strip: a label, underlined in its colour when it is the
    /// current one. Only tabs use the underline; toggles light with a tint.
    Tab,
}

/// Something drawn on a button instead of a label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    /// Pointing left or right, for steps and nudges.
    Left,
    Right,
    /// Pointing down: a dropdown's caret.
    Down,
    /// Three sliders: the settings.
    Settings,
    /// A dot: chosen, or already there.
    Check,
    /// A record: the whole collection.
    Record,
    /// A music folder.
    Folder,
    /// A removable drive (USB).
    Drive,
    /// A crate: an open box.
    Crate,
    /// A playlist: lines, in order.
    Playlist,
    /// A clock: history and earlier sets.
    Clock,
    /// Two overlapping rings: what fits the track playing.
    Matching,
}

impl Painter {
    pub fn new(scale: f32, pressed: Vec<UiAction>) -> Self {
        Self {
            scene: Scene {
                background: th().background,
                ..Scene::default()
            },
            scale,
            hits: Vec::new(),
            pressed,
            popup: false,
            touch: false,
            cue_labels: Default::default(),
            tier: Tier::Plain,
            segment_right: None,
            hover: None,
            knob_hover: false,
        }
    }

    /// Quiet buttons for the mouse; boxes for fingers, which need something to aim at.
    pub fn quiet_tier(&self) -> Tier {
        match self.touch {
            true => Tier::Plain,
            false => Tier::Quiet,
        }
    }

    /// Whether the mouse is over the control drawn in `area`.
    pub fn hovered(&self, area: Area) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        self.hover.is_some_and(|h| {
            near(h.x, area.x)
                && near(h.y, area.y)
                && near(h.width, area.width)
                && near(h.height, area.height)
        })
    }

    /// Draw the buttons `draw` draws as `tier`.
    pub fn tiered(&mut self, tier: Tier, draw: impl FnOnce(&mut Self)) {
        let was = std::mem::replace(&mut self.tier, tier);
        draw(self);
        self.tier = was;
    }

    /// A segmented group: one dark well around `area`, with the buttons `draw` draws
    /// inside it as segments, hairlines between them.
    pub fn segmented(&mut self, area: Area, draw: impl FnOnce(&mut Self)) {
        let r = self.px(4.0);
        self.rounded(area, r, th().well);
        self.push(
            Rect::new(area.x, area.y, area.width, area.height, th().line)
                .rounded(r)
                .stroke(self.px(1.0)),
        );
        let was = std::mem::replace(&mut self.tier, Tier::Segment);
        self.segment_right = None;
        draw(self);
        self.tier = was;
        self.segment_right = None;
    }

    pub fn px(&self, logical: f32) -> f32 {
        logical * self.scale
    }

    /// A size for the mouse, or for fingers.
    pub fn finger(&self, mouse: f32, finger: f32) -> f32 {
        match self.touch {
            true => finger,
            false => mouse,
        }
    }

    pub fn push(&mut self, rect: Rect) {
        match self.popup {
            true => self.scene.popup_rects.push(rect),
            false => self.scene.rects.push(rect),
        }
    }

    /// Draw what `draw` draws over everything else (popups, toasts, drag feedback).
    pub fn popup(&mut self, draw: impl FnOnce(&mut Self)) {
        let was = std::mem::replace(&mut self.popup, true);
        draw(self);
        self.popup = was;
    }

    pub fn fill(&mut self, area: Area, color: Color) {
        self.push(Rect::new(area.x, area.y, area.width, area.height, color));
    }

    pub fn rounded(&mut self, area: Area, radius: f32, color: Color) {
        self.push(Rect::new(area.x, area.y, area.width, area.height, color).rounded(radius));
    }

    /// Drawn over the waveforms (markers, playheads, overlays).
    pub fn overlay(&mut self, rect: Rect) {
        match self.popup {
            true => self.scene.popup_rects.push(rect),
            false => self.scene.overlay.push(rect),
        }
    }

    pub fn overlay_fill(&mut self, area: Area, color: Color) {
        self.overlay(Rect::new(area.x, area.y, area.width, area.height, color));
    }

    pub fn text(&mut self, text: Text) {
        match self.popup {
            true => self.scene.popup_texts.push(text),
            false => self.scene.texts.push(text),
        }
    }

    /// Top of a line of `size` text centred vertically in `area`.
    pub fn text_y(area: Area, size: f32) -> f32 {
        area.y + (area.height - size * 1.3) / 2.0
    }

    /// A line of text centred vertically in `area`, aligned within it, clipped to it.
    pub fn label(
        &mut self,
        area: Area,
        content: impl Into<String>,
        size: f32,
        color: Color,
        align: Align,
    ) {
        let size = self.px(size);
        let x = match align {
            Align::Left => area.x,
            Align::Center => area.centre_x(),
            Align::Right => area.right(),
        };
        self.text(
            Text::new(content, x, Self::text_y(area, size), size, color)
                .align(align)
                .max_width(area.width.max(1.0)),
        );
    }

    /// Like [`Painter::label`], bold.
    pub fn bold(
        &mut self,
        area: Area,
        content: impl Into<String>,
        size: f32,
        color: Color,
        align: Align,
    ) {
        let size = self.px(size);
        let x = match align {
            Align::Left => area.x,
            Align::Center => area.centre_x(),
            Align::Right => area.right(),
        };
        self.text(
            Text::new(content, x, Self::text_y(area, size), size, color)
                .bold()
                .align(align)
                .max_width(area.width.max(1.0)),
        );
    }

    /// A raised panel: rounded, a touch lighter at the top in looks with a sheen.
    pub fn panel(&mut self, area: Area) {
        let l = look();
        let rect = Rect::new(area.x, area.y, area.width, area.height, th().panel)
            .rounded(self.px(l.panel_radius));
        match l.sheen > 0.0 {
            true => self.push(rect.with_color(th().panel_top).gradient(th().panel)),
            false => self.push(rect),
        }
    }

    /// Cover art in the square `area`, corners rounded by `radius` logical pixels; a
    /// quiet placeholder (a record's outline) when there is none.
    pub fn art(&mut self, area: Area, image: Option<&std::sync::Arc<dj_ui::Image>>, radius: f32) {
        let r = self.px(radius);
        match image {
            Some(image) => self.scene.images.push(dj_ui::ImageView {
                data: std::sync::Arc::clone(image),
                x: area.x,
                y: area.y,
                width: area.width,
                height: area.height,
                radius: r,
                opacity: 1.0,
            }),
            None => {
                self.rounded(area, r, th().button_top);
                let d = area.width.min(area.height) * 0.56;
                let ring = Rect::new(
                    area.centre_x() - d / 2.0,
                    area.y + (area.height - d) / 2.0,
                    d,
                    d,
                    th().dim_text.with_alpha(0.55),
                );
                let full = |thickness: f32| Shape::Arc {
                    thickness,
                    start: 0.0,
                    end: 2.0 * PI,
                };
                self.push(ring.shape(full(self.px(1.0))));
                let hole = d * 0.24;
                self.push(
                    Rect::new(
                        area.centre_x() - hole / 2.0,
                        area.y + (area.height - hole) / 2.0,
                        hole,
                        hole,
                        th().dim_text.with_alpha(0.55),
                    )
                    .shape(full(hole)),
                );
            }
        }
    }

    /// A sunken well inside a panel.
    pub fn well(&mut self, area: Area) {
        let r = self.px(look().small_radius);
        self.rounded(area, r, th().well);
    }

    /// A chip or tag in `color`: tinted, with a thin outline. Returns the colour for
    /// its text. `over` draws it over the waveforms.
    pub fn chip(&mut self, area: Area, color: Color, over: bool) -> Color {
        let r = self.px(look().small_radius + 0.5);
        let body = Rect::new(area.x, area.y, area.width, area.height, color).rounded(r);
        // Over a waveform the tint has to hide what is under it.
        let (under, alpha) = match over {
            true => (Some(th().lane.with_alpha(0.92)), 0.3),
            false => (None, 0.16),
        };
        let parts = [
            under.map(|c| body.with_color(c)),
            Some(body.with_color(color.with_alpha(alpha))),
            Some(body.with_color(color.with_alpha(0.55)).stroke(self.px(1.0))),
        ];
        for rect in parts.into_iter().flatten() {
            match over {
                true => self.overlay(rect),
                false => self.push(rect),
            }
        }
        // Over a busy waveform, plain light text reads best (lanes are dark in every
        // theme).
        match over {
            true => th().ink_light,
            false => self.lit_ink(color),
        }
    }

    /// Text on a lit (not solid) control in `color`.
    pub fn lit_ink(&self, color: Color) -> Color {
        lift(readable(color))
    }

    pub fn hit(&mut self, area: Area, control: Control) {
        self.hits.push(Hit { area, control });
    }

    /// The body of a button, and the colour for its label. Lit buttons show `color`
    /// as the look says (a tint or an edge); `solid` ones (PLAY, CUE) fill with it.
    /// Held buttons darken.
    fn button_body(
        &mut self,
        area: Area,
        on: bool,
        color: Color,
        held: bool,
        solid: bool,
    ) -> Color {
        match self.tier {
            Tier::Plain => {}
            Tier::Segment => return self.segment_body(area, on, color, held),
            Tier::Pad => return self.pad_body(area, on, color, held),
            Tier::Quiet => return self.quiet_body(area, on, color, held),
            Tier::Tab => return self.tab_body(area, on, color, held),
        }
        let l = look();
        let r = self.px(l.control_radius);
        let rect = Rect::new(area.x, area.y, area.width, area.height, th().button_top).rounded(r);
        let body = |c: Color| match l.sheen > 0.0 {
            true => rect.with_color(lighter(c, l.sheen)).gradient(c),
            false => rect.with_color(c),
        };
        // Unlit controls are a quiet surface with no outline, so a row of them reads as
        // one group rather than a grid of boxes. Lit ones take a tint and an edge in
        // their colour; `solid` ones (PLAY, CUE) a stronger tint, never a full fill.
        let (tint, edge) = match (solid, held) {
            (true, false) => (0.22, 0.85),
            (true, true) => (0.34, 0.85),
            (false, false) => (0.13, 0.5),
            (false, true) => (0.26, 0.5),
        };
        match (on, held) {
            (true, _) => {
                self.push(body(th().button_bottom));
                self.push(rect.with_color(color.with_alpha(tint)));
                self.push(rect.with_color(color.with_alpha(edge)).stroke(self.px(1.0)));
                self.lit_ink(color)
            }
            (false, true) => {
                self.push(body(th().button_held));
                th().text
            }
            (false, false) => match self.hovered(area) {
                true => {
                    self.push(body(mix(th().button_top, th().button_held, 0.5)));
                    th().text
                }
                false => {
                    self.push(body(th().button_top));
                    th().soft_text
                }
            },
        }
    }

    fn segment_body(&mut self, area: Area, on: bool, color: Color, held: bool) -> Color {
        if let Some(right) = self.segment_right
            && area.x >= right - 0.5
            && area.x - right <= self.px(4.0)
        {
            let x = ((right + area.x) / 2.0).round();
            let h = area.height * 0.5;
            self.fill(
                Area::new(x, area.y + (area.height - h) / 2.0, self.px(1.0), h),
                th().line,
            );
        }
        self.segment_right = Some(area.right());
        let r = self.px(look().small_radius + 1.0);
        let inner = area.inset(self.px(2.0));
        match (on, held) {
            (true, _) => {
                let alpha = match held {
                    true => 0.32,
                    false => 0.2,
                };
                self.rounded(inner, r, color.with_alpha(alpha));
                self.lit_ink(color)
            }
            (false, true) => {
                self.rounded(inner, r, th().button_held);
                th().strong_text
            }
            (false, false) => match self.hovered(area) {
                true => {
                    self.rounded(inner, r, th().button_top);
                    th().strong_text
                }
                false => th().text.with_alpha(0.78),
            },
        }
    }

    fn pad_body(&mut self, area: Area, on: bool, color: Color, held: bool) -> Color {
        let r = self.px(2.0);
        match (on, held) {
            (true, _) => {
                let amount = match held {
                    true => 0.45,
                    false => 0.26,
                };
                self.rounded(area, r, mix(th().button_bottom, color, amount));
                let stripe = Area::new(area.x, area.y, area.width, self.px(2.0));
                self.rounded(stripe, r, color);
                th().strong_text
            }
            (false, true) => {
                self.rounded(area, r, th().button_held);
                th().text
            }
            (false, false) => match self.hovered(area) {
                true => {
                    self.rounded(area, r, mix(th().button_top, th().button_held, 0.5));
                    th().soft_text
                }
                false => {
                    self.rounded(area, r, th().button_top);
                    th().dim_text
                }
            },
        }
    }

    /// A quiet button's well, a little inside `area` so neighbours don't touch, then
    /// the same states as a segment.
    fn quiet_body(&mut self, area: Area, on: bool, color: Color, held: bool) -> Color {
        let inset_x = self.px(2.0).min(area.width * 0.1);
        let inset_y = self.px(1.0).min(area.height * 0.1);
        let well = Area::new(
            area.x + inset_x,
            area.y + inset_y,
            area.width - inset_x * 2.0,
            area.height - inset_y * 2.0,
        );
        let r = self.px(4.0);
        self.rounded(well, r, th().well);
        self.push(
            Rect::new(well.x, well.y, well.width, well.height, th().line)
                .rounded(r)
                .stroke(self.px(1.0)),
        );
        let r = self.px(look().small_radius + 1.0);
        let inner = well.inset(self.px(2.0));
        match (on, held) {
            (true, _) => {
                let alpha = match held {
                    true => 0.32,
                    false => 0.2,
                };
                self.rounded(inner, r, color.with_alpha(alpha));
                self.lit_ink(color)
            }
            (false, true) => {
                self.rounded(inner, r, th().button_held);
                th().strong_text
            }
            (false, false) => match self.hovered(area) {
                true => {
                    self.rounded(inner, r, th().button_top);
                    th().strong_text
                }
                false => th().text.with_alpha(0.78),
            },
        }
    }

    fn tab_body(&mut self, area: Area, on: bool, color: Color, held: bool) -> Color {
        match (on, held) {
            (true, _) => {
                let w = self.px(14.0).min(area.width);
                let bar = Area::new(
                    area.centre_x() - w / 2.0,
                    area.bottom() - self.px(2.0),
                    w,
                    self.px(2.0),
                );
                self.rounded(bar, self.px(1.0), color);
                self.lit_ink(color)
            }
            (false, true) => th().strong_text,
            (false, false) => match self.hovered(area) {
                true => th().text,
                false => th().soft_text,
            },
        }
    }

    /// A round button: the transport's PLAY and CUE, the only round controls, so they
    /// lead. Lit, it rings in `color`.
    fn round_body(&mut self, area: Area, on: bool, color: Color, held: bool) -> Color {
        let d = area.width.min(area.height);
        let (x, y) = (area.centre_x() - d / 2.0, area.y + (area.height - d) / 2.0);
        let disc = |c: Color| {
            Rect::new(x, y, d, d, c).shape(Shape::Arc {
                thickness: d,
                start: 0.0,
                end: 2.0 * PI,
            })
        };
        let ring = |c: Color, w: f32| {
            Rect::new(x, y, d, d, c).shape(Shape::Arc {
                thickness: w,
                start: 0.0,
                end: 2.0 * PI,
            })
        };
        let fill = match (on, held) {
            (_, true) => th().button_held,
            (false, false) if self.hovered(area) => mix(th().button_top, th().button_held, 0.5),
            (true, false) => mix(th().button_bottom, color, 0.16),
            (false, false) => th().button_top,
        };
        self.push(disc(fill));
        match on {
            true => {
                self.push(ring(color, self.px(2.0)));
                self.lit_ink(color)
            }
            false => {
                self.push(ring(th().soft_text.with_alpha(0.3), self.px(1.0)));
                th().text
            }
        }
    }

    /// A round button with a label.
    pub fn round_button(
        &mut self,
        area: Area,
        label: &str,
        on: bool,
        color: Color,
        action: UiAction,
    ) {
        let held = self.pressed.contains(&action);
        let ink = self.round_body(area, on, color, held);
        let size = (area.height.min(area.width) / self.scale * 0.22).clamp(9.0, 13.0);
        self.bold(area, label, size, ink, Align::Center);
        self.hit(area, Control::Button(action));
    }

    /// A round button with an icon.
    pub fn round_icon_button(
        &mut self,
        area: Area,
        icon: Icon,
        on: bool,
        color: Color,
        action: UiAction,
    ) {
        let held = self.pressed.contains(&action);
        let ink = self.round_body(area, on, color, held);
        let size = area.height.min(area.width) * 0.3;
        // A play triangle looks centred a little right of the true centre.
        let nudge = match icon {
            Icon::Play => size * 0.08,
            _ => 0.0,
        };
        let area = Area::new(area.x + nudge, area.y, area.width, area.height);
        self.icon(area, icon, size, ink);
        self.hit(area, Control::Button(action));
    }

    /// The size of a button's label. Fingers' buttons are tall, so there it is the width
    /// that limits it.
    fn button_text(&self, area: Area, label: &str) -> f32 {
        let size = match self.tier {
            Tier::Plain => (area.height / self.scale * 0.3).clamp(text::CAPTION, text::LABEL + 1.0),
            // Segments and text buttons are labels first: one size, readable.
            Tier::Segment | Tier::Quiet | Tier::Tab => text::LABEL + 1.0,
            Tier::Pad => text::LABEL + 1.5,
        };
        if !self.touch {
            return size;
        }
        let width = area.width / self.scale - 6.0;
        let fits = width / (label.chars().count().max(1) as f32 * 0.7);
        size.min(fits).max(7.0)
    }

    /// A clickable button with a label. `on` lights it in `color`.
    pub fn button(&mut self, area: Area, label: &str, on: bool, color: Color, action: UiAction) {
        self.button_with(area, label, on, color, action, false);
    }

    fn button_with(
        &mut self,
        area: Area,
        label: &str,
        on: bool,
        color: Color,
        action: UiAction,
        solid: bool,
    ) {
        let held = self.pressed.contains(&action);
        let ink = self.button_body(area, on, color, held, solid);
        let size = self.button_text(area, label);
        self.bold(area, label, size, ink, Align::Center);
        self.hit(area, Control::Button(action));
    }

    /// A button whose label, when off, is drawn in `color` (a mode or colour hint).
    pub fn tinted_button(
        &mut self,
        area: Area,
        label: &str,
        on: bool,
        color: Color,
        action: UiAction,
    ) {
        let held = self.pressed.contains(&action);
        let ink = self.button_body(area, on, color, held, false);
        let ink = match on || held {
            true => ink,
            false => readable(color),
        };
        let size = self.button_text(area, label);
        self.bold(area, label, size, ink, Align::Center);
        self.hit(area, Control::Button(action));
    }

    /// A clickable button with an icon.
    pub fn icon_button(
        &mut self,
        area: Area,
        icon: Icon,
        on: bool,
        color: Color,
        action: UiAction,
    ) {
        self.icon_button_with(area, icon, on, color, action, false);
    }

    fn icon_button_with(
        &mut self,
        area: Area,
        icon: Icon,
        on: bool,
        color: Color,
        action: UiAction,
        solid: bool,
    ) {
        let held = self.pressed.contains(&action);
        let ink = self.button_body(area, on, color, held, solid);
        let size = (area.height.min(area.width) * 0.38).min(self.px(20.0));
        self.icon(area, icon, size, ink);
        self.hit(area, Control::Button(action));
    }

    /// An icon `size` pixels tall, centred in `area`.
    pub fn icon(&mut self, area: Area, icon: Icon, size: f32, color: Color) {
        let cx = area.centre_x();
        let cy = area.y + area.height / 2.0;
        let triangle = |turns: u8, w: f32| {
            Rect::new(cx - w / 2.0, cy - size / 2.0, w, size, color).shape(Shape::Triangle {
                quarter_turns: turns,
            })
        };
        match icon {
            Icon::Play => self.push(triangle(0, size)),
            Icon::Right => self.push(triangle(0, size * 0.7)),
            Icon::Left => self.push(triangle(2, size * 0.7)),
            Icon::Down => self.push(
                Rect::new(cx - size / 2.0, cy - size * 0.3, size, size * 0.6, color)
                    .shape(Shape::Triangle { quarter_turns: 1 }),
            ),
            Icon::Settings => {
                let w = size * 1.15;
                let line = self.px(1.5).max(1.0);
                let knob = size * 0.32;
                for (row, offset) in [(-1.0, -0.22), (0.0, 0.22), (1.0, -0.05)] {
                    let y = cy + row * size * 0.38;
                    self.push(Rect::new(cx - w / 2.0, y - line / 2.0, w, line, color));
                    let x = cx + offset * w;
                    self.push(
                        Rect::new(x - knob / 2.0, y - knob / 2.0, knob, knob, color)
                            .rounded(knob / 2.0),
                    );
                }
            }
            Icon::Check => {
                let d = size * 0.6;
                self.push(Rect::new(cx - d / 2.0, cy - d / 2.0, d, d, color).rounded(d / 2.0));
            }
            Icon::Record | Icon::Clock | Icon::Matching => {
                let line = self.px(1.2).max(1.0);
                let ring = |x: f32, d: f32, c: Color| {
                    Rect::new(x - d / 2.0, cy - d / 2.0, d, d, c).shape(Shape::Arc {
                        thickness: line,
                        start: 0.0,
                        end: 2.0 * PI,
                    })
                };
                match icon {
                    Icon::Record => {
                        self.push(ring(cx, size, color));
                        let hole = size * 0.3;
                        self.push(
                            Rect::new(cx - hole / 2.0, cy - hole / 2.0, hole, hole, color)
                                .rounded(hole / 2.0),
                        );
                    }
                    Icon::Clock => {
                        self.push(ring(cx, size, color));
                        let hand = size * 0.32;
                        self.push(Rect::new(cx - line / 2.0, cy - hand, line, hand, color));
                        self.push(Rect::new(
                            cx - line / 2.0,
                            cy - line / 2.0,
                            hand * 0.8,
                            line,
                            color,
                        ));
                    }
                    _ => {
                        let d = size * 0.72;
                        self.push(ring(cx - size * 0.18, d, color));
                        self.push(ring(cx + size * 0.18, d, color));
                    }
                }
            }
            Icon::Folder | Icon::Drive | Icon::Crate | Icon::Playlist => {
                let line = self.px(1.2).max(1.0);
                let w = size * 1.1;
                let (x, top) = (cx - w / 2.0, cy - size * 0.4);
                let h = size * 0.8;
                match icon {
                    Icon::Folder => {
                        let tab = Rect::new(x, top - size * 0.12, w * 0.42, size * 0.24, color)
                            .rounded(self.px(1.0));
                        self.push(tab);
                        self.push(
                            Rect::new(x, top, w, h, color)
                                .rounded(self.px(1.5))
                                .stroke(line),
                        );
                    }
                    Icon::Drive => {
                        let h = size * 0.5;
                        let y = cy - h / 2.0;
                        self.push(
                            Rect::new(x, y, w, h, color)
                                .rounded(self.px(1.5))
                                .stroke(line),
                        );
                        let dot = line * 1.6;
                        self.push(
                            Rect::new(x + w - dot - line * 2.0, cy - dot / 2.0, dot, dot, color)
                                .rounded(dot / 2.0),
                        );
                    }
                    Icon::Crate => {
                        self.push(
                            Rect::new(x, top, w, h, color)
                                .rounded(self.px(1.0))
                                .stroke(line),
                        );
                        self.push(Rect::new(x, top + h * 0.38, w, line, color));
                    }
                    _ => {
                        for (i, share) in [1.0, 1.0, 0.6].into_iter().enumerate() {
                            let y = top + h * (0.08 + 0.42 * i as f32);
                            self.push(Rect::new(x, y, w * share, line, color).rounded(line / 2.0));
                        }
                    }
                }
            }
            Icon::Pause => {
                let bar = size * 0.3;
                for x in [cx - size * 0.35, cx + size * 0.05] {
                    self.push(
                        Rect::new(x, cy - size / 2.0, bar, size, color).rounded(self.px(1.0)),
                    );
                }
            }
        }
    }

    /// A rotary knob in `area` (a square at its top, label below). `value` is 0..1;
    /// `centred` knobs light from twelve o'clock. Drag up or down to turn; double-click
    /// resets.
    pub fn knob(
        &mut self,
        area: Area,
        label: &str,
        value: f32,
        centred: bool,
        color: Color,
        slider: Slider,
    ) {
        let label_h = self.px(12.0);
        let d = (area.height - label_h).min(area.width).max(4.0);
        let dial = Area::new(area.centre_x() - d / 2.0, area.y, d, d);
        let hit = Area::new(area.x, area.y, area.width, d);
        self.knob_hover = self.hovered(hit);
        self.dial(dial, value, centred, color);
        self.knob_hover = false;
        let label_area = Area::new(area.x, dial.bottom(), area.width, label_h);
        self.label(
            label_area,
            label,
            self.finger(text::CAPTION, text::LABEL),
            th().soft_text,
            Align::Center,
        );
        self.hit(
            Area::new(area.x, area.y, area.width, d),
            Control::Slider(slider, Drag::Knob),
        );
    }

    /// A knob filling the height of `area`, with no label.
    pub fn small_knob(&mut self, area: Area, value: f32, color: Color, slider: Slider) {
        let d = area.height.min(area.width).max(4.0);
        let dial = Area::new(
            area.centre_x() - d / 2.0,
            area.y + (area.height - d) / 2.0,
            d,
            d,
        );
        self.dial(dial, value, false, color);
        self.hit(area, Control::Slider(slider, Drag::Knob));
    }

    /// The ring and cap of a knob in the square `dial`.
    fn dial(&mut self, dial: Area, value: f32, centred: bool, color: Color) {
        let d = dial.width;
        let start = -KNOB_SWEEP / 2.0;
        let angle = start + value.clamp(0.0, 1.0) * KNOB_SWEEP;
        let track = self.px(2.0);
        let ring = |from: f32, to: f32, c: Color| {
            Rect::new(dial.x, dial.y, d, d, c).shape(Shape::Arc {
                thickness: track,
                start: from,
                end: to,
            })
        };
        self.push(ring(start, -start, th().line));
        let (from, to) = match centred {
            true => (angle.min(0.0), angle.max(0.0)),
            false => (start, angle),
        };
        if to - from > 0.01 {
            self.push(ring(from, to, color));
        }
        // Cap: a disc lit from above, with a pointer dot.
        let cap = d - track * 2.0 - self.px(6.0);
        let cap_area = Area::new(
            dial.centre_x() - cap / 2.0,
            dial.y + (d - cap) / 2.0,
            cap,
            cap,
        );
        let disc = Shape::Arc {
            thickness: cap,
            start: 0.0,
            end: 2.0 * PI,
        };
        let cap_rect = Rect::new(cap_area.x, cap_area.y, cap, cap, th().knob_bottom).shape(disc);
        self.push(cap_rect);
        let edge = match self.knob_hover {
            true => th().soft_text,
            false => th().line,
        };
        self.push(cap_rect.with_color(edge).shape(Shape::Arc {
            thickness: self.px(1.0),
            start: 0.0,
            end: 2.0 * PI,
        }));
        // The pointer: a short line from the cap's edge towards its centre.
        let half_width = self.px(0.9) / (cap / 2.0).max(1.0);
        self.push(cap_rect.with_color(th().strong_text).shape(Shape::Arc {
            thickness: cap * 0.3,
            start: angle - half_width,
            end: angle + half_width,
        }));
    }

    /// A horizontal fader with a centre detent: `value` 0..1, left to right, lit from the
    /// detent to the cap.
    pub fn horizontal_fader(&mut self, area: Area, value: f32, color: Color, slider: Slider) {
        let cap_w = self.px(self.finger(16.0, 34.0));
        let slot_h = self.px(4.0);
        let travel = (area.width - cap_w).max(1.0);
        let left = area.x + cap_w / 2.0;
        let middle = area.y + area.height / 2.0;
        let detent = left + travel / 2.0;
        let mark = Area::new(detent - self.px(0.5), area.y, self.px(1.0), area.height);
        self.fill(mark, th().soft_text);
        let slot = Area::new(left, middle - slot_h / 2.0, travel, slot_h);
        self.rounded(slot, slot_h / 2.0, th().well);
        let at = left + travel * value.clamp(0.0, 1.0);
        let lit = Area::new(at.min(detent), slot.y, (at - detent).abs(), slot_h);
        self.rounded(lit, slot_h / 2.0, color);
        let cap = Area::new(at - cap_w / 2.0, area.y, cap_w, area.height);
        self.fader_cap(cap);
        let line = Area::new(
            at - self.px(1.0),
            cap.y + self.px(3.0),
            self.px(2.0),
            cap.height - self.px(6.0),
        );
        self.fill(line, th().text);
        self.hit(
            area,
            Control::Slider(slider, Drag::Horizontal { left, travel }),
        );
    }

    /// A vertical fader: `value` 0..1, bottom to top (or top to bottom when `inverted`,
    /// like a tempo fader, where up is slower). `centre` draws a centre detent line.
    pub fn fader(
        &mut self,
        area: Area,
        value: f32,
        inverted: bool,
        centre: bool,
        color: Color,
        slider: Slider,
    ) {
        let cap_h = self.px(self.finger(16.0, 28.0));
        let slot_w = self.px(4.0);
        let travel = (area.height - cap_h).max(1.0);
        let top = area.y + cap_h / 2.0;
        // Scale marks.
        for i in 0..=10 {
            let y = top + travel * i as f32 / 10.0;
            let major = i % 5 == 0;
            let w = match major {
                true => self.px(7.0),
                false => self.px(4.0),
            };
            let mark_color = match centre && i == 5 {
                true => th().soft_text,
                false => th().line,
            };
            for x in [area.x, area.right() - w] {
                self.fill(Area::new(x, y - self.px(0.5), w, self.px(1.0)), mark_color);
            }
        }
        let slot = Area::new(area.centre_x() - slot_w / 2.0, top, slot_w, travel);
        self.rounded(slot, slot_w / 2.0, th().well);
        let position = match inverted {
            true => value.clamp(0.0, 1.0),
            false => 1.0 - value.clamp(0.0, 1.0),
        };
        let cy = top + travel * position;
        // Lit from the detent (or the bottom) to the cap.
        let (from, to) = match centre {
            true => (top + travel / 2.0, cy),
            false => (area.bottom() - cap_h / 2.0, cy),
        };
        let (y0, y1) = (from.min(to), from.max(to));
        self.rounded(Area::new(slot.x, y0, slot_w, y1 - y0), slot_w / 2.0, color);
        let cap_w = (area.width - self.px(6.0)).min(self.px(self.finger(34.0, 46.0)));
        let cap = Area::new(
            area.centre_x() - cap_w / 2.0,
            cy - cap_h / 2.0,
            cap_w,
            cap_h,
        );
        self.fader_cap(cap);
        self.fill(
            Area::new(
                cap.x + self.px(3.0),
                cy - self.px(1.0),
                cap.width - self.px(6.0),
                self.px(2.0),
            ),
            th().text,
        );
        let drag = Drag::Vertical {
            inverted,
            top: area.y + cap_h / 2.0,
            travel,
        };
        self.hit(area, Control::Slider(slider, drag));
    }

    /// A fader's cap.
    fn fader_cap(&mut self, cap: Area) {
        let rect = Rect::new(cap.x, cap.y, cap.width, cap.height, th().fader_top)
            .rounded(self.px(look().small_radius));
        match look().sheen > 0.0 {
            true => self.push(rect.gradient(th().fader_bottom)),
            false => self.push(rect.with_color(mix_color(th().fader_top, th().fader_bottom))),
        }
        self.push(
            rect.with_color(th().soft_text.with_alpha(0.35))
                .stroke(self.px(1.0)),
        );
    }

    /// A vertical LED-style level meter, `level` 0..1 (1 = full scale).
    pub fn meter(&mut self, area: Area, level: f32) {
        self.fill(area, th().well);
        let level = level.clamp(0.0, 1.0);
        if level > 0.0 {
            self.push(
                Rect::new(area.x, area.y, area.width, area.height, th().meter_high)
                    .gradient(th().meter_low),
            );
            self.fill(
                Area::new(area.x, area.y, area.width, area.height * (1.0 - level)),
                th().well,
            );
        }
        // Segments.
        let step = self.px(4.0);
        let mut y = area.bottom() - step;
        while y > area.y {
            self.fill(Area::new(area.x, y, area.width, self.px(1.0)), th().well);
            y -= step;
        }
    }
}

/// Text colour that reads on a `background` fill.
pub use super::theme::ink_on;

/// Halfway between two colours.
fn mix_color(a: Color, b: Color) -> Color {
    Color::rgba(
        (a.r + b.r) / 2.0,
        (a.g + b.g) / 2.0,
        (a.b + b.b) / 2.0,
        (a.a + b.a) / 2.0,
    )
}

/// `color` a little towards white.
fn lighter(color: Color, by: f32) -> Color {
    Color::rgba(
        color.r + (1.0 - color.r) * by * 0.25,
        color.g + (1.0 - color.g) * by * 0.25,
        color.b + (1.0 - color.b) * by * 0.25,
        color.a,
    )
}

/// A lit label's colour, brightened a touch so it reads on a dark tint.
fn lift(color: Color) -> Color {
    let luminance = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    match luminance < 0.2 && th().ink_on(th().panel) == th().ink_light {
        true => Color::rgba(
            color.r + (1.0 - color.r) * 0.25,
            color.g + (1.0 - color.g) * 0.25,
            color.b + (1.0 - color.b) * 0.25,
            color.a,
        ),
        false => color,
    }
}

pub(super) trait WithColor {
    fn with_color(self, color: Color) -> Self;
}

impl WithColor for Rect {
    fn with_color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }
}
