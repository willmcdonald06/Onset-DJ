// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Around the decks: the top bar, notices and the keyboard help.

use dj_audio_io::{HISTOGRAM_BUCKETS, StatsSnapshot};
use dj_engine::{DeckId, FxControl, FxSnapshot, FxTarget};
use dj_ui::{Align, Color, Rect};

use super::deck_view::beats_label;
use super::layout::{Area, Layout};
use super::painter::Tier;
use super::painter::{Icon, Painter};
use super::theme::*;
use super::{Control, Slider, UiAction};

/// Keyboard shortcuts, as shown by HELP: (keys, what they do).
const SHORTCUTS: [(&str, &str); 33] = [
    ("Space", "play / pause the selected deck"),
    ("C (hold)", "cue"),
    ("Tab", "select the next deck"),
    ("1 – 8", "hot cues (stem pads in STEMS mode)"),
    ("M", "pads: STEMS / HOT CUE"),
    ("N", "pads: SAMPLER / HOT CUE"),
    ("I / O", "loop in / out"),
    ("L", "4-beat loop"),
    ("[ / ]", "halve / double the loop"),
    ("← / →", "seek (whole bars with quantize)"),
    ("↑ / ↓", "tempo, fine (hold to glide)"),
    ("Page Up / Down", "tempo, 1% steps"),
    (", / .", "bend (nudge) slower / faster"),
    ("R", "tempo range"),
    ("S", "sync on / off"),
    ("K", "key lock"),
    ("Q", "quantize"),
    ("J", "slip mode"),
    ("D", "reverse"),
    ("P", "headphone cue"),
    ("E", "eject (a stopped deck)"),
    ("+ / −", "zoom the waveforms"),
    ("F", "beat FX on / off"),
    ("G", "next effect"),
    ("Z / X", "FX length shorter / longer"),
    ("V", "tap the FX tempo"),
    ("B", "browser keys: ↑/↓ select, ←/→ views, Enter load"),
    ("/", "search the browser"),
    ("Esc", "leave the browser or search"),
    ("W", "record the main output on / off"),
    ("U", "settings (also the button at the top right)"),
    ("T", "test tone"),
    ("F11", "fullscreen on / off"),
];

pub struct TopBar<'a> {
    pub quantize: bool,
    pub zoom_seconds: f64,
    pub stats: &'a StatsSnapshot,
    /// An audio device is open.
    pub sound: bool,
    pub help: bool,
    /// Kick offset in ms between two playing decks, and which (the first is ahead
    /// when positive).
    pub phase_ms: Option<(f64, DeckId, DeckId)>,
    /// The decks on screen, for the FX target buttons.
    pub decks: &'a [DeckId],
    pub fx: FxSnapshot,
    /// Seconds recorded so far, while recording.
    pub recording: Option<f64>,
}

impl Painter {
    /// The top bar's background.
    pub(super) fn bar(&mut self, area: Area) {
        self.push(
            Rect::new(area.x, area.y, area.width, area.height, th().panel_top).gradient(th().panel),
        );
        self.fill(
            Area::new(
                area.x,
                area.bottom() - self.px(1.0),
                area.width,
                self.px(1.0),
            ),
            th().line,
        );
    }

    /// The bar along the top. Its controls are plain labels, with the ones that pick
    /// between options (FX target, zoom) in segmented groups: no row of boxes.
    pub fn top_bar(&mut self, area: Area, v: TopBar<'_>) {
        self.tiered(Tier::Text, |p| p.top_bar_inner(area, v));
    }

    fn top_bar_inner(&mut self, area: Area, v: TopBar<'_>) {
        self.bar(area);
        let inner = Area::new(
            area.x + self.px(12.0),
            area.y + self.px(5.0),
            area.width - self.px(24.0),
            area.height - self.px(10.0),
        );

        // Left: the name, then audio health.
        let (name, rest) = inner.split_left(self.px(96.0), self.px(12.0));
        self.wordmark(name);
        let (health, rest) = rest.split_left(self.px(118.0), self.px(10.0));
        self.audio_health(health, v.stats, v.sound);
        // REC lights up and shows how long it has been recording.
        let (rec, rest) = rest.split_left(self.px(54.0), self.px(8.0));
        let label = match v.recording {
            Some(seconds) => crate::recorder::clock(seconds),
            None => "Rec".to_string(),
        };
        self.button(
            rec,
            &label,
            v.recording.is_some(),
            th().danger,
            UiAction::Record,
        );
        self.divider(inner, rec.right() + self.px(4.0));

        // Right: settings, help, zoom, quantize.
        let gap = self.px(6.0);
        let (settings, rest) = rest.split_right(self.px(30.0), gap);
        self.icon_button(
            settings,
            super::painter::Icon::Settings,
            false,
            th().text,
            UiAction::Settings(super::settings_view::SettingsAction::Open),
        );
        let (help, rest) = rest.split_right(self.px(26.0), gap * 2.0);
        self.button(help, "?", v.help, th().text, UiAction::Help);
        self.divider(inner, help.x - gap);
        let (zoom_in, rest) = rest.split_right(self.px(24.0), 0.0);
        let (zoom_label, rest) = rest.split_right(self.px(40.0), 0.0);
        let (zoom_out, rest) = rest.split_right(self.px(24.0), gap * 2.0);
        let group = Area::new(
            zoom_out.x,
            zoom_out.y + self.px(2.0),
            zoom_in.right() - zoom_out.x,
            zoom_out.height - self.px(4.0),
        );
        self.segmented(group, |p| {
            let row = |a: Area| Area::new(a.x, group.y, a.width, group.height);
            p.button(row(zoom_out), "−", false, th().text, UiAction::Zoom(1.25));
            p.label(
                row(zoom_label),
                format!("{:.1} s", v.zoom_seconds),
                10.5,
                th().soft_text,
                Align::Center,
            );
            p.button(
                row(zoom_in),
                "+",
                false,
                th().text,
                UiAction::Zoom(1.0 / 1.25),
            );
        });
        let (quantize, rest) = rest.split_right(self.px(86.0), gap * 2.0);
        self.button(
            quantize,
            "Quantize",
            v.quantize,
            th().text,
            UiAction::Quantize,
        );
        self.divider(inner, quantize.x - gap);

        // Centre: tempo and effects, as one run of groups centred on the window: the
        // phase meter, the effect and its length, its target, level and tempo. What
        // doesn't fit is left out, least needed first.
        self.centre_zone(rest, area.centre_x(), &v);
    }

    /// A hairline between groups of controls in `row`, at `x`.
    fn divider(&mut self, row: Area, x: f32) {
        let h = row.height * 0.6;
        self.fill(
            Area::new(x.round(), row.y + (row.height - h) / 2.0, self.px(1.0), h),
            th().line,
        );
    }

    /// The product's mark and name, left aligned in `area`.
    pub(super) fn wordmark(&mut self, area: Area) {
        let size = self.px(20.0).round();
        let (mark, text) = area.split_left(size, self.px(7.0));
        let (left, top) = (
            mark.x.round(),
            (area.y + (area.height - size) / 2.0).round(),
        );
        let pixels = crate::brand::mark(size as u32);
        for (i, pixel) in pixels.chunks_exact(4).enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = left + (i % size as usize) as f32;
            let y = top + (i / size as usize) as f32;
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(srgb_to_linear);
            let color = Color::rgba(r, g, b, pixel[3] as f32 / 255.0);
            self.push(Rect::new(x, y, 1.0, 1.0, color));
        }
        let (onset, dj) = text.split_left(self.px(43.0), self.px(4.0));
        self.bold(onset, "Onset", 14.0, th().strong_text, Align::Left);
        self.label(dj, "DJ", 14.0, th().soft_text, Align::Left);
    }

    /// The top bar's centre: see [`Self::top_bar_inner`].
    fn centre_zone(&mut self, room: Area, centre_x: f32, v: &TopBar<'_>) {
        #[derive(Clone, Copy, PartialEq)]
        enum Part {
            Phase,
            Effect,
            Length,
            Target,
            Level,
            Tap,
        }
        let gap = self.px(12.0);
        let deck_w = match v.decks.len() > 2 {
            true => 18.0,
            false => 24.0,
        };
        let width = |p: &Painter, part: Part| match part {
            Part::Phase => p.px(200.0),
            Part::Effect => p.px(34.0 + 20.0 + 62.0 + 20.0),
            Part::Length => p.px(20.0 + 44.0 + 20.0),
            Part::Target => p.px(deck_w * v.decks.len() as f32 + 40.0),
            Part::Level => p.px(22.0),
            Part::Tap => p.px(36.0 + 34.0),
        };
        let mut parts = vec![
            Part::Phase,
            Part::Effect,
            Part::Length,
            Part::Target,
            Part::Level,
            Part::Tap,
        ];
        let total = |p: &Painter, parts: &[Part]| {
            parts.iter().map(|&part| width(p, part)).sum::<f32>()
                + gap * parts.len().saturating_sub(1) as f32
        };
        for drop in [
            Part::Level,
            Part::Length,
            Part::Phase,
            Part::Target,
            Part::Tap,
        ] {
            if total(self, &parts) <= room.width {
                break;
            }
            parts.retain(|&p| p != drop);
        }
        if parts.is_empty() || total(self, &parts) > room.width {
            return;
        }
        let w = total(self, &parts);
        let x = (centre_x - w / 2.0).clamp(room.x, room.right() - w);
        let mut rest = Area::new(x, room.y, w, room.height);
        let fx = v.fx;
        let fx_color = match fx.kind.has_tail() {
            true => th().echo,
            false => th().filter,
        };
        // Groups are a little shorter than the bar's row.
        let group_of =
            |p: &Painter, a: Area| Area::new(a.x, a.y + p.px(2.0), a.width, a.height - p.px(4.0));
        for part in parts {
            let (cell, after) = rest.split_left(width(self, part), gap);
            rest = after;
            match part {
                Part::Phase => self.phase_meter(cell, v.phase_ms),
                Part::Effect => {
                    let group = group_of(self, cell);
                    self.segmented(group, |p| {
                        let (on, r) = group.split_left(p.px(34.0), 0.0);
                        p.button(on, "FX", fx.on, fx_color, UiAction::Fx(FxControl::ToggleOn));
                        let (prev, r) = r.split_left(p.px(20.0), 0.0);
                        let step = |n| UiAction::Fx(FxControl::StepKind(n));
                        p.icon_button(prev, Icon::Left, false, th().text, step(-1));
                        let (kind, next) = r.split_left(p.px(62.0), 0.0);
                        let name = sentence_case(fx.kind.label());
                        p.button(kind, &name, false, th().text, step(1));
                        p.icon_button(next, Icon::Right, false, th().text, step(1));
                    });
                }
                Part::Length => {
                    let group = group_of(self, cell);
                    self.segmented(group, |p| {
                        let step = |n| UiAction::Fx(FxControl::StepBeats(n));
                        let (shorter, r) = group.split_left(p.px(20.0), 0.0);
                        p.icon_button(shorter, Icon::Left, false, th().text, step(-1));
                        let (beats, longer) = r.split_left(p.px(44.0), 0.0);
                        p.label(beats, beats_label(fx.beats), 10.5, th().text, Align::Center);
                        p.icon_button(longer, Icon::Right, false, th().text, step(1));
                    });
                }
                Part::Target => {
                    let group = group_of(self, cell);
                    let targets: Vec<_> = v
                        .decks
                        .iter()
                        .map(|&d| (d.letter(), FxTarget::Deck(d), th().decks[d.index()]))
                        .chain([("Main", FxTarget::Main, th().text)])
                        .collect();
                    self.segmented(group, |p| {
                        let mut cells = group;
                        for (label, target, color) in targets {
                            let w = match target {
                                FxTarget::Main => p.px(40.0),
                                FxTarget::Deck(_) => p.px(deck_w),
                            };
                            let (cell, after) = cells.split_left(w, 0.0);
                            let action = UiAction::Fx(FxControl::SetTarget(target));
                            p.button(cell, label, fx.target == target, color, action);
                            cells = after;
                        }
                    });
                }
                Part::Level => self.small_knob(cell, fx.level, fx_color, Slider::FxLevel),
                Part::Tap => {
                    // TAP shows the FX tempo; once tapped, a click on the tempo goes
                    // back to following the decks.
                    let group = group_of(self, cell);
                    self.segmented(group, |p| {
                        let (tap, bpm) = group.split_left(p.px(36.0), 0.0);
                        p.button(
                            tap,
                            "Tap",
                            fx.tapped,
                            th().cue,
                            UiAction::Fx(FxControl::Tap),
                        );
                        let ink = match fx.tapped {
                            true => th().cue,
                            false => th().soft_text,
                        };
                        p.label(bpm, format!("{:.0}", fx.bpm), 10.5, ink, Align::Center);
                        if fx.tapped {
                            p.hit(bpm, Control::Button(UiAction::Fx(FxControl::AutoTempo)));
                        }
                    });
                }
            }
        }
    }

    /// Callback-duration histogram (log-scaled bars) and the xrun count.
    pub(super) fn audio_health(&mut self, area: Area, stats: &StatsSnapshot, sound: bool) {
        let bar_w = self.px(3.0);
        let gap = self.px(1.0);
        let max_count = stats.histogram.iter().copied().max().unwrap_or(0).max(1);
        for (i, &count) in stats.histogram.iter().enumerate() {
            let fraction = ((count as f32 + 1.0).ln() / (max_count as f32 + 1.0).ln()).min(1.0);
            let h = (area.height - self.px(4.0)) * fraction;
            let color = match i {
                10 => th().danger,
                7..=9 => th().warning,
                _ => th().histogram,
            };
            self.fill(
                Area::new(
                    area.x + i as f32 * (bar_w + gap),
                    area.bottom() - self.px(2.0) - h,
                    bar_w,
                    h,
                ),
                color,
            );
        }
        let x = area.x + HISTOGRAM_BUCKETS as f32 * (bar_w + gap) + self.px(8.0);
        let (text, color) = match (sound, stats.xruns) {
            (false, _) => ("No audio".to_string(), th().danger),
            (true, 0) => ("Audio OK".to_string(), th().soft_text),
            (true, 1) => ("1 dropout".to_string(), th().danger),
            (true, n) => (format!("{n} dropouts"), th().danger),
        };
        self.label(
            Area::new(x, area.y, area.right() - x, area.height),
            text,
            10.0,
            color,
            Align::Left,
        );
    }

    /// A message at the bottom of the window, over the browser; with the touch layout,
    /// whose transport is there, under the top bar unless the settings are open.
    pub fn notice(&mut self, layout: &Layout, message: &str, settings: bool) {
        self.popup(|p| {
            let w = (layout.width * 0.6).min(p.px(720.0));
            let h = p.px(34.0);
            let area = Area::new(
                (layout.width - w) / 2.0,
                match layout.touch.is_some() && !settings {
                    true => layout.waveforms[0].y + p.px(8.0),
                    false => layout.height - h - p.px(18.0),
                },
                w,
                h,
            );
            p.push(
                Rect::new(area.x, area.y, area.width, area.height, th().popup)
                    .gradient(th().popup_bottom)
                    .rounded(p.px(6.0)),
            );
            p.push(
                Rect::new(area.x, area.y, area.width, area.height, th().line)
                    .rounded(p.px(6.0))
                    .stroke(p.px(1.0)),
            );
            p.rounded(
                Area::new(area.x, area.y, p.px(4.0), area.height),
                p.px(2.0),
                th().warning,
            );
            p.label(
                area.inset_x(p.px(16.0)),
                message,
                12.0,
                th().text,
                Align::Left,
            );
        });
    }

    /// The keyboard shortcuts, over everything; a click anywhere closes it.
    pub fn help(&mut self, layout: &Layout) {
        self.popup(|p| {
            let screen = Area::new(0.0, 0.0, layout.width, layout.height);
            p.fill(screen, th().scrim);
            let row_h = p.px(22.0);
            let rows = SHORTCUTS.len().div_ceil(2);
            let w = p.px(760.0).min(layout.width - p.px(32.0));
            let h = row_h * rows as f32 + p.px(80.0);
            let panel = Area::new((layout.width - w) / 2.0, (layout.height - h) / 2.0, w, h);
            p.push(
                Rect::new(panel.x, panel.y, panel.width, panel.height, th().popup)
                    .gradient(th().popup_bottom)
                    .rounded(p.px(8.0)),
            );
            let inner = panel.inset(p.px(20.0));
            let (title, list) = inner.split_top(p.px(24.0), p.px(12.0));
            p.bold(title, "Keyboard", 16.0, th().text, Align::Left);
            p.label(
                title,
                "Everything here is also a button. Click anywhere to close.",
                11.0,
                th().soft_text,
                Align::Right,
            );
            for (column, area) in list.columns(2, p.px(24.0)).enumerate() {
                for (i, (keys, what)) in SHORTCUTS.iter().skip(column * rows).take(rows).enumerate()
                {
                    let row = Area::new(area.x, area.y + i as f32 * row_h, area.width, row_h);
                    let (key_area, text) = row.split_left(p.px(116.0), p.px(10.0));
                    p.bold(key_area, *keys, 11.0, th().cue, Align::Right);
                    p.label(text, *what, 12.0, th().text, Align::Left);
                }
            }
            p.hit(screen, Control::Button(UiAction::Help));
        });
    }
}

/// "ECHO" as "Echo": the engine's names are in capitals.
fn sentence_case(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
