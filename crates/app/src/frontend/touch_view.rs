// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The touch layout's top bar, decks, mixer and beat FX: the same controls as the other
//! layouts', at sizes fingers hit. What is needed all the time is always there; the rest
//! is one tap away, in the deck's tools.

use dj_analysis::KeyNotation;
use dj_engine::{DeckAction, DeckId, FxControl, FxSnapshot, FxTarget, Transport};
use dj_ui::Align;

use super::chrome::TopBar;
use super::deck_view::{DeckView, KeyDisplay, beats_label};
use super::layout::Area;
use super::mixer_view::{MAIN_METER, MixerView};
use super::painter::{Icon, Painter, Tier};
use super::settings_view::SettingsAction;
use super::theme::*;
use super::touch::{DeckTool, TouchAction};
use super::touch_layout::{Opened, PHONE_CROSSFADER, PHONE_FADER, TouchAreas};
use super::waves::deck_letter;
use super::{KEY_NUDGE, PadMode, Slider, UiAction, clock};

/// What a deck's tools show besides the pads.
pub struct DeckTools<'a> {
    pub tool: DeckTool,
    /// EDIT was pressed: the next hot cue tapped is named and coloured.
    pub edit_armed: bool,
    pub mixer: &'a MixerView<'a>,
    pub fx: &'a FxSnapshot,
}

/// How large a deck's letter, title and figures are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header {
    Small,
    Large,
    /// To be read from behind a controller.
    Huge,
}

pub(super) const PAD_TOOLS: [(&str, PadMode); 7] = [
    ("Cues", PadMode::HotCue),
    ("Beat loop", PadMode::Loop),
    ("Roll", PadMode::Roll),
    ("Jump", PadMode::Jump),
    ("Stems", PadMode::Stems),
    ("Sample", PadMode::Sampler),
    ("Grid", PadMode::Grid),
];
/// A phone's tools that aren't pads.
const PHONE_TOOLS: [(&str, DeckTool); 4] = [
    ("Loop", DeckTool::Loop),
    ("EQ", DeckTool::Eq),
    ("FX", DeckTool::Fx),
    ("Main", DeckTool::Main),
];

impl Painter {
    /// The touch top bar: text actions with finger-sized hit areas, zoom in a group.
    pub fn touch_top_bar(
        &mut self,
        area: Area,
        v: TopBar<'_>,
        opened: Opened,
        t: TouchAreas,
        controls: Option<bool>,
    ) {
        self.tiered(Tier::Quiet, |p| {
            p.touch_top_bar_inner(area, v, opened, t, controls)
        });
    }

    fn touch_top_bar_inner(
        &mut self,
        area: Area,
        v: TopBar<'_>,
        opened: Opened,
        t: TouchAreas,
        controls: Option<bool>,
    ) {
        self.bar(area);
        let inner = Area::new(
            area.x + self.px(8.0),
            area.y + self.px(3.0),
            area.width - self.px(16.0),
            area.height - self.px(6.0),
        );
        let gap = self.px(6.0);
        // Right: the library and the settings.
        let (settings, rest) = inner.split_right(self.px(46.0), gap);
        self.icon_button(
            settings,
            Icon::Settings,
            false,
            th().text,
            UiAction::Settings(SettingsAction::Open),
        );
        let library_w = match t.phone {
            true => 84.0,
            false => 112.0,
        };
        let (library, rest) = rest.split_right(self.px(library_w), gap * 2.0);
        self.button(
            library,
            "Library",
            opened.library,
            th().text,
            UiAction::Touch(TouchAction::Library),
        );
        let mut rest = rest;
        if let Some(on) = controls {
            let w = match t.phone {
                true => 92.0,
                false => 112.0,
            };
            let (view, left) = rest.split_right(self.px(w), gap * 2.0);
            let action = UiAction::Touch(TouchAction::View);
            self.button(view, "Controls", on, th().text, action);
            rest = left;
        }
        if t.phone && t.controller && !opened.library {
            let (menu, left) = rest.split_right(self.px(64.0), gap * 2.0);
            let close = UiAction::Touch(TouchAction::Menu);
            self.button(menu, "Menu", true, th().text, close);
            rest = left;
        }
        if !t.phone {
            let (zoom, left) = rest.split_right(self.px(92.0), gap * 2.0);
            self.segmented(zoom, |p| {
                let (zoom_out, zoom_in) = zoom.split_left(zoom.width / 2.0, 0.0);
                p.button(zoom_out, "−", false, th().text, UiAction::Zoom(1.25));
                p.button(zoom_in, "+", false, th().text, UiAction::Zoom(1.0 / 1.25));
            });
            rest = left;
            if area.width >= self.px(1000.0) {
                let (name, left) = rest.split_left(self.px(96.0), gap);
                self.wordmark(name);
                rest = left;
            }
        }
        let (rec, left) = rest.split_left(self.px(62.0), gap);
        let label = match v.recording {
            Some(seconds) => crate::recorder::clock(seconds),
            None => "Rec".to_string(),
        };
        let recording = v.recording.is_some();
        self.button(rec, &label, recording, th().danger, UiAction::Record);
        let (quantize, left) = left.split_left(self.px(94.0), gap);
        self.button(
            quantize,
            "Quantize",
            v.quantize,
            th().cue,
            UiAction::Quantize,
        );
        rest = left;
        if !t.phone && !opened.library && !t.controller {
            let (fx, left) = rest.split_left(self.px(62.0), gap);
            // Lit while open, and tinted while the effect is on though closed.
            let label = match v.fx.on {
                true => "FX on",
                false => "FX",
            };
            self.button(
                fx,
                label,
                opened.fx || v.fx.on,
                th().echo,
                UiAction::Touch(TouchAction::Fx),
            );
            rest = left;
        }
        // Sound trouble matters more than the phase.
        let trouble = !v.sound || v.stats.xruns > 0;
        let health_w = self.px(118.0);
        if trouble && rest.width >= health_w {
            let (health, left) = rest.split_left(health_w, gap * 2.0);
            self.audio_health(health, v.stats, v.sound);
            rest = left;
        }
        if rest.width >= self.px(150.0) {
            let w = rest.width.min(self.px(260.0));
            let x = rest.centre_x() - w / 2.0;
            self.phase_meter(Area::new(x, rest.y, w, rest.height), v.phase_ms);
        }
    }

    pub fn touch_deck(&mut self, v: DeckView<'_>, tools: DeckTools<'_>, t: TouchAreas) {
        self.deck_frame(v.area, v.deck, v.selected);
        match t.phone {
            true => self.phone_deck(&v, &tools),
            false => self.tablet_deck(&v, &tools),
        }
    }

    fn tablet_deck(&mut self, v: &DeckView<'_>, tools: &DeckTools<'_>) {
        let gap = self.px(6.0);
        let inner = v.area.inset(self.px(8.0));
        let (header, rest) = inner.split_top(self.px(46.0), gap);
        self.touch_header(v, header, Header::Large);
        let (overview, rest) = rest.split_top(self.px(44.0), gap);
        self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(v, overview);

        // Tempo on the outer edge, the transport in the bottom corner: under the thumbs.
        let tempo_w = self.px(54.0);
        let (tempo, body) = match v.deck.is_left() {
            true => rest.split_left(tempo_w, gap * 1.5),
            false => rest.split_right(tempo_w, gap * 1.5),
        };
        let transport_h = (body.height * 0.18).clamp(self.px(54.0), self.px(84.0));
        let (tempo, key) = tempo.split_bottom(transport_h, gap);
        self.tempo_column(v, tempo);
        self.key_button(v, key);
        let (body, transport) = body.split_bottom(transport_h, gap);
        self.touch_transport(v, transport);
        let (body, loops) = body.split_bottom(self.px(44.0), gap);
        self.touch_loops(v, loops);

        let (tabs, body) = body.split_top(self.px(44.0), gap);
        let shares = PAD_TOOLS.map(|(label, _)| label.len() as f32 + 3.0);
        let cells = tabs.shares(shares, self.px(3.0));
        for (cell, (label, mode)) in cells.into_iter().zip(PAD_TOOLS) {
            self.tool_tab(cell, label, v.pads.mode == mode, v.deck, mode);
        }
        // Without room for the options under the tabs the pads keep theirs.
        let options_h = self.px(40.0);
        let body = match body.height >= options_h + self.px(76.0) {
            true => {
                let (options, body) = body.split_top(options_h, gap);
                self.pad_options(v, tools, options);
                body
            }
            false => body,
        };
        self.touch_pads(v, body);
    }

    fn phone_deck(&mut self, v: &DeckView<'_>, tools: &DeckTools<'_>) {
        let gap = self.px(4.0);
        let inner = v.area.inset(self.px(5.0));
        let (header, rest) = inner.split_top(self.px(44.0), gap);
        self.phone_header(v, header);
        let (overview, rest) = rest.split_top(self.px(24.0), gap);
        self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(v, overview);
        let (tempo, body) = match v.deck.is_left() {
            true => rest.split_left(self.px(40.0), gap),
            false => rest.split_right(self.px(40.0), gap),
        };
        let transport_h = self.px(46.0);
        let (tempo, key) = tempo.split_bottom(transport_h, gap);
        self.tempo_column(v, tempo);
        self.key_button(v, key);
        let (body, transport) = body.split_bottom(transport_h, gap);
        let cells = transport.shares([1.2, 1.2, 1.0], gap);
        self.cue_play_sync(v, cells);
        // The tool showing (tap to pick another), and the bends.
        let (bar, body) = body.split_top(self.px(36.0), gap);
        let [pick, slow, fast] = bar.shares([1.7, 1.0, 1.0], gap);
        self.bends(v, slow, fast);
        let name = match tools.tool {
            DeckTool::Pads => PAD_TOOLS
                .iter()
                .find(|(_, mode)| *mode == v.pads.mode)
                .map_or("", |(label, _)| label),
            tool => PHONE_TOOLS
                .iter()
                .find(|(_, t)| *t == tool)
                .map_or("Tools", |(label, _)| label),
        };
        let picking = tools.tool == DeckTool::Pick;
        let (next, color) = match picking {
            true => (DeckTool::Pads, th().decks[v.deck.index()]),
            false => (DeckTool::Pick, th().decks[v.deck.index()]),
        };
        let action = UiAction::Touch(TouchAction::Tool(v.deck, next));
        self.tinted_button(pick, &format!("{name} ▾"), picking, color, action);
        match tools.tool {
            DeckTool::Pads => {
                let (options, body) = body.split_top(self.px(34.0), gap);
                self.pad_options(v, tools, options);
                self.touch_pads(v, body);
            }
            DeckTool::Pick => self.tool_grid(v, body),
            DeckTool::Loop => self.phone_loops(v, body),
            DeckTool::Eq => self.phone_eq(v, tools.mixer, body),
            DeckTool::Fx => self.phone_fx(tools.fx, body),
            DeckTool::Main => self.phone_main(tools.mixer, body),
        }
    }

    /// A deck over the library: what it plays, and its transport.
    pub fn touch_strip(&mut self, v: DeckView<'_>, t: TouchAreas) {
        if v.area.height <= 0.0 {
            return;
        }
        self.deck_frame(v.area, v.deck, v.selected);
        let inner = v.area.inset(self.px(6.0));
        let gap = self.px(6.0);
        if t.controller {
            // What is left of the track comes before its picture.
            let share = match t.phone {
                true => 0.74,
                false => 0.62,
            };
            let (header, overview) = inner.split_left(inner.width * share, gap);
            self.touch_header(&v, header, Header::Small);
            self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
            self.stems_progress(&v, overview);
            return;
        }
        let share = match t.phone {
            true => 0.42,
            false => 0.36,
        };
        let (header, transport) = inner.split_left(inner.width * (1.0 - share), gap);
        self.touch_header(&v, header, Header::Small);
        let cells = transport.shares([1.0, 1.0, 1.0], gap);
        self.cue_play_sync(&v, cells);
    }

    /// The deck's letter (tap to select it), title and artist, key, BPM and time.
    pub(super) fn touch_header(&mut self, v: &DeckView<'_>, area: Area, size: Header) {
        let d = v.d;
        let color = th().decks[v.deck.index()];
        let gap = self.px(match size {
            Header::Small => 6.0,
            _ => 8.0,
        });
        let tile_w = match size {
            Header::Small => area.height.min(self.px(26.0)),
            _ => area.height,
        };
        let (tile, rest) = area.split_left(tile_w, gap);
        self.deck_tile(v, tile);
        if d.track.is_none() {
            // The way to the library, where the eye is.
            let action = UiAction::Touch(TouchAction::LoadTo(v.deck));
            let (load, _) = rest.split_left(self.px(130.0).min(rest.width), 0.0);
            self.tiered(Tier::Quiet, |p| {
                p.button(load, "Load a track", false, th().text, action)
            });
            return;
        }
        // Little room: the time goes first, then the key.
        let (big, small, time_w, bpm_w) = match size {
            Header::Small => (14.0, 10.0, 64.0, 56.0),
            Header::Large => (18.0, 11.5, 84.0, 70.0),
            Header::Huge => (25.0, 12.5, 116.0, 100.0),
        };
        // A title as large would only be a shorter one.
        let title = match size {
            Header::Huge => 18.0,
            _ => big * 0.8,
        };
        let room = rest.width / self.px(1.0);
        let mut rest = rest;
        if room >= 210.0 {
            let (time, left) = rest.split_right(self.px(time_w), gap);
            let (top, bottom) = time.split_top(time.height * 0.58, 0.0);
            let remaining = clock(d.length.saturating_sub(d.position), v.sample_rate);
            self.bold(top, format!("-{remaining}"), big, th().text, Align::Right);
            let passed = clock(d.position, v.sample_rate);
            self.label(bottom, passed, small, th().soft_text, Align::Right);
            rest = left;
        }
        let (bpm, mut rest) = rest.split_right(self.px(bpm_w), gap);
        let (top, bottom) = bpm.split_top(bpm.height * 0.58, 0.0);
        let ink = match d.sync_master {
            true => color,
            false => th().text,
        };
        self.bold(top, v.bpm_text(), big, ink, Align::Right);
        let tempo = (d.tempo_rate - 1.0) * 100.0;
        let soft = th().soft_text;
        self.label(bottom, format!("{tempo:+.2}%"), small, soft, Align::Right);
        if let Some(k) = v.key.filter(|_| room >= 170.0) {
            let (cell, left) = rest.split_right(self.px(40.0), gap);
            let h = self.px(22.0);
            let chip = Area::new(cell.x, cell.y + (cell.height - h) / 2.0, cell.width, h);
            self.key_chip(chip, k, v.notation);
            rest = left;
        }
        let (top, bottom) = rest.split_top(rest.height * 0.55, 0.0);
        match v.info {
            None => self.label(top, "Loading…", title, th().soft_text, Align::Left),
            Some(info) => {
                self.bold(top, &*info.title, title, th().text, Align::Left);
                if let Some(artist) = &info.artist {
                    self.label(bottom, &**artist, small, th().soft_text, Align::Left);
                }
            }
        }
    }

    /// The deck's cover (a placeholder without one): tap to select the deck. Which
    /// deck it is shows in the panel's top edge, as on the desktop.
    fn deck_tile(&mut self, v: &DeckView<'_>, tile: Area) {
        let side = tile.width.min(tile.height);
        let cover = Area::new(tile.x, tile.y + (tile.height - side) / 2.0, side, side);
        self.art(cover, v.art.as_ref(), 4.0);
        let select = UiAction::Select(v.deck);
        self.hit(tile, super::Control::Button(select));
    }

    /// The key as text in its colour, with a green dot when it mixes with the other
    /// deck's.
    fn key_chip(&mut self, chip: Area, k: KeyDisplay, notation: KeyNotation) {
        let ink = mix(readable(key_color(k.key)), th().text, 0.3);
        if k.compatible {
            let d = self.px(6.0);
            let dot = Area::new(chip.x, chip.y + (chip.height - d) / 2.0, d, d);
            self.rounded(dot, d / 2.0, th().play);
        }
        let name = k.key.name(notation);
        self.bold(chip, name, 15.0, ink, Align::Center);
    }

    /// The letter, then the title over the BPM, key and time: there is no room beside it.
    fn phone_header(&mut self, v: &DeckView<'_>, area: Area) {
        let gap = self.px(5.0);
        if v.d.track.is_none() {
            self.touch_header(v, area, Header::Small);
            return;
        }
        let tile_w = self.px(26.0);
        let (tile, rest) = area.split_left(tile_w, gap);
        self.deck_tile(v, tile);
        let (top, bottom) = rest.split_top(rest.height * 0.42, 0.0);
        match v.info {
            None => self.label(top, "Loading…", 12.0, th().soft_text, Align::Left),
            Some(info) => self.bold(top, &*info.title, 12.0, th().text, Align::Left),
        }
        let [bpm, key, time] = bottom.shares([1.2, 0.8, 1.2], gap);
        let ink = match v.d.sync_master {
            true => th().decks[v.deck.index()],
            false => th().text,
        };
        self.bold(bpm, v.bpm_text(), 15.0, ink, Align::Left);
        if let Some(k) = v.key {
            let h = self.px(20.0);
            let y = key.y + (key.height - h) / 2.0;
            self.key_chip(Area::new(key.x, y, key.width, h), k, v.notation);
        }
        let remaining = clock(v.d.length.saturating_sub(v.d.position), v.sample_rate);
        let ink = th().text;
        self.bold(time, format!("-{remaining}"), 15.0, ink, Align::Right);
    }

    /// CUE and PLAY in the deck's outer corner, SYNC and the bends inside them.
    fn touch_transport(&mut self, v: &DeckView<'_>, area: Area) {
        let gap = self.px(6.0);
        let (cells, slow, fast) = match v.deck.is_left() {
            true => {
                let [cue, play, sync, slow, fast] = area.shares([1.5, 1.5, 1.2, 0.9, 0.9], gap);
                ([cue, play, sync], slow, fast)
            }
            false => {
                let [slow, fast, sync, cue, play] = area.shares([0.9, 0.9, 1.2, 1.5, 1.5], gap);
                ([cue, play, sync], slow, fast)
            }
        };
        self.cue_play_sync(v, cells);
        self.bends(v, slow, fast);
    }

    /// The bends, as one group when they touch.
    fn bends(&mut self, v: &DeckView<'_>, slow: Area, fast: Area) {
        let group = Area::new(slow.x, slow.y, fast.right() - slow.x, slow.height);
        let slow = Area::new(slow.x, slow.y, group.width / 2.0, slow.height);
        let fast = Area::new(slow.right(), fast.y, group.width / 2.0, fast.height);
        self.segmented(group, |p| {
            for (cell, icon, by) in [
                (slow, Icon::Left, -KEY_NUDGE),
                (fast, Icon::Right, KEY_NUDGE),
            ] {
                p.icon_button(cell, icon, false, th().text, UiAction::Nudge(v.deck, by));
            }
        });
    }

    fn cue_play_sync(&mut self, v: &DeckView<'_>, [cue, play, sync]: [Area; 3]) {
        let (d, deck) = (v.d, v.deck);
        let playing = d.transport.is_moving();
        let cue_lit = d.track.is_some()
            && (d.transport == Transport::CuePreview || (!playing && d.position == d.cue));
        // The hero pair, round as on the desktop.
        let round = |a: Area| {
            let d = a.width.min(a.height);
            Area::new(a.centre_x() - d / 2.0, a.y + (a.height - d) / 2.0, d, d)
        };
        self.round_button(round(cue), "Cue", cue_lit, th().cue, UiAction::Cue(deck));
        let icon = match playing {
            true => Icon::Pause,
            false => Icon::Play,
        };
        let action = UiAction::Deck(deck, DeckAction::PlayPause);
        self.round_icon_button(round(play), icon, playing, th().play, action);
        let label = match d.sync_master && d.sync_lock {
            true => "Master",
            false => "Sync",
        };
        self.segmented(sync, |p| {
            p.button(sync, label, d.sync_lock, th().play, UiAction::Sync(deck))
        });
    }

    pub(super) fn key_button(&mut self, v: &DeckView<'_>, area: Area) {
        let action = UiAction::Deck(v.deck, DeckAction::ToggleKeyLock);
        self.segmented(area, |p| {
            p.button(area, "Key", v.d.key_lock, th().key_lock, action)
        });
    }

    pub(super) fn loop_label(v: &DeckView<'_>) -> String {
        let d = v.d;
        let active = d.loop_region.zip(d.grid).filter(|_| d.loop_active);
        let beats = active.map_or(v.loop_beats, |(r, g)| (r.len() / g.period) as f32);
        format!("Loop {}", beats_label(beats))
    }

    /// Halve, the auto loop, double.
    fn auto_loop(&mut self, v: &DeckView<'_>, [halve, size, double]: [Area; 3]) {
        let deck = v.deck;
        let half = UiAction::LoopSize(deck, 0.5);
        self.icon_button(halve, Icon::Left, false, th().text, half);
        let label = Self::loop_label(v);
        let on = v.d.loop_active;
        self.button(size, &label, on, th().loops, UiAction::AutoLoop(deck));
        let twice = UiAction::LoopSize(deck, 2.0);
        self.icon_button(double, Icon::Right, false, th().text, twice);
    }

    fn loop_edges(&mut self, v: &DeckView<'_>, [start, end, again]: [Area; 3]) {
        let set = v.d.loop_in.is_some();
        for (cell, label, on, action) in [
            (start, "In", set, DeckAction::LoopIn),
            (end, "Out", false, DeckAction::LoopOut),
            (again, "Reloop", false, DeckAction::ReloopExit),
        ] {
            let action = UiAction::Deck(v.deck, action);
            self.button(cell, label, on, th().loops, action);
        }
    }

    /// Two groups: ‹ Loop 4 › and In | Out | Reloop.
    fn touch_loops(&mut self, v: &DeckView<'_>, area: Area) {
        let [size_group, edge_group] = area.shares([3.8, 3.5], self.px(10.0));
        self.segmented(size_group, |p| {
            p.auto_loop(v, size_group.shares([0.9, 2.0, 0.9], 0.0));
        });
        self.segmented(edge_group, |p| {
            p.loop_edges(v, edge_group.shares([1.0, 1.0, 1.5], 0.0));
        });
    }

    /// SLIP and REV.
    pub(super) fn deck_modes(&mut self, v: &DeckView<'_>, [slip, reverse]: [Area; 2]) {
        let action = UiAction::Deck(v.deck, DeckAction::ToggleSlipMode);
        self.button(slip, "Slip", v.d.slip_mode, th().filter, action);
        let action = UiAction::Deck(v.deck, DeckAction::ToggleReverse);
        self.button(reverse, "Rev", v.d.reverse, th().warning, action);
    }

    /// A tab of the pads' tab strip: a text action, lit in the deck's colour.
    fn tool_tab(&mut self, area: Area, label: &str, active: bool, deck: DeckId, mode: PadMode) {
        let color = th().decks[deck.index()];
        let action = UiAction::PadMode(deck, mode);
        self.tiered(Tier::Tab, |p| p.button(area, label, active, color, action));
    }

    /// What the pads' mode has besides pads, then SLIP and REV.
    fn pad_options(&mut self, v: &DeckView<'_>, tools: &DeckTools<'_>, area: Area) {
        self.tiered(Tier::Quiet, |p| p.pad_options_in(v, tools, area));
    }

    fn pad_options_in(&mut self, v: &DeckView<'_>, tools: &DeckTools<'_>, area: Area) {
        let gap = self.px(5.0);
        let deck = v.deck;
        match v.pads.mode {
            PadMode::HotCue => {
                let [edit, delete, slip, reverse] = area.shares([1.0; 4], gap);
                let (edit_label, armed) = match tools.edit_armed {
                    true => ("Tap a cue", true),
                    false => ("Edit", false),
                };
                let arm = UiAction::Touch(TouchAction::EditCue(deck));
                self.button(edit, edit_label, armed, th().cue, arm);
                self.delete_arm(v, delete);
                self.deck_modes(v, [slip, reverse]);
            }
            PadMode::Sampler => {
                // A phone has SLIP and REV with the loops.
                let (area, modes) = match area.width < self.px(300.0) {
                    true => (area, None),
                    false => {
                        let (modes, left) = area.split_right(area.width * 0.32, gap);
                        (left, Some(modes))
                    }
                };
                let [level, sync, mode, delete] = area.shares([0.8, 1.0, 1.0, 1.1], gap);
                self.small_knob(level, v.sampler.level, th().text, Slider::SamplerLevel);
                let on = v.sampler.sync;
                self.button(sync, "Sync", on, th().play, UiAction::SamplerSync);
                let label = match v.pads.mode_armed {
                    true => "Pad?",
                    false => "Mode",
                };
                let arm = UiAction::SamplerModeArm(deck);
                self.button(mode, label, v.pads.mode_armed, th().cue, arm);
                self.delete_arm(v, delete);
                if let Some(modes) = modes {
                    self.deck_modes(v, modes.shares([1.0, 1.0], gap));
                }
            }
            _ => {
                let [_, slip, reverse] = area.shares([2.0, 1.0, 1.0], gap);
                self.deck_modes(v, [slip, reverse]);
            }
        }
    }

    fn delete_arm(&mut self, v: &DeckView<'_>, area: Area) {
        let label = match (v.pads.delete_armed, v.pads.mode) {
            (true, PadMode::Sampler) => "Pad?",
            (true, _) => "Tap a cue",
            (false, _) => "Delete",
        };
        let armed = v.pads.delete_armed;
        self.button(area, label, armed, th().danger, UiAction::DeleteArm(v.deck));
    }

    /// The eight pads, in two rows of four like a controller's.
    pub(super) fn touch_pads(&mut self, v: &DeckView<'_>, area: Area) {
        let cells = self.grid::<4>(area, 2);
        self.tiered(Tier::Pad, |p| {
            for (i, pad) in cells.into_iter().enumerate() {
                p.pad(v, pad, i);
            }
        });
    }

    /// `rows` rows of `N` cells.
    fn grid<const N: usize>(&self, area: Area, rows: usize) -> Vec<Area> {
        let gap = self.px(6.0);
        let h = ((area.height - gap * (rows - 1) as f32) / rows as f32).max(0.0);
        (0..rows)
            .flat_map(|r| {
                let y = area.y + r as f32 * (h + gap);
                Area::new(area.x, y, area.width, h).shares([1.0; N], gap)
            })
            .collect()
    }

    fn tool_grid(&mut self, v: &DeckView<'_>, area: Area) {
        let color = th().decks[v.deck.index()];
        let pads = PAD_TOOLS
            .iter()
            .map(|&(label, mode)| (label, UiAction::PadMode(v.deck, mode)));
        let others = PHONE_TOOLS.iter().map(|&(label, tool)| {
            let action = TouchAction::Tool(v.deck, tool);
            (label, UiAction::Touch(action))
        });
        let cells = self.grid::<3>(area, 4);
        for (cell, (label, action)) in cells.into_iter().zip(pads.chain(others)) {
            self.tinted_button(cell, label, false, color, action);
        }
    }

    fn phone_loops(&mut self, v: &DeckView<'_>, area: Area) {
        let cells = self.grid::<4>(area, 2);
        self.loop_edges(v, [cells[0], cells[1], cells[2]]);
        self.deck_modes(v, [cells[3], cells[7]]);
        self.auto_loop(v, [cells[4], cells[5], cells[6]]);
    }

    fn phone_eq(&mut self, v: &DeckView<'_>, m: &MixerView<'_>, area: Area) {
        // Two rows of three, the filter under the EQ.
        let cells = self.grid::<3>(area, 2);
        let [trim, high, mid, low, filter] = eq_knobs(v.deck, m);
        let knobs = [high, mid, low, trim, filter];
        for (cell, (label, value, color, slider)) in cells.into_iter().zip(knobs) {
            self.knob(cell, label, value, true, color, slider);
        }
    }

    fn phone_main(&mut self, m: &MixerView<'_>, area: Area) {
        let s = &m.state.master;
        let (meter, area) = area.split_left(self.px(6.0), self.px(6.0));
        self.meter(meter, m.meters[MAIN_METER]);
        let cells = self.grid::<2>(area, 2);
        let ink = th().text;
        self.knob(cells[0], "Main", s.main_level, false, ink, Slider::Main);
        let phones = s.phones_level;
        self.knob(cells[1], "Phones", phones, false, ink, Slider::Phones);
        let cue = th().cue;
        self.knob(cells[2], "Cue mix", s.cue_mix, false, cue, Slider::CueMix);
        let split = cells[3].inset(self.px(6.0));
        self.button(split, "Split", s.split_cue, cue, UiAction::SplitCue);
    }

    fn phone_fx(&mut self, fx: &FxSnapshot, area: Area) {
        let gap = self.px(4.0);
        let rows = self.grid::<1>(area, 4);
        let [on, tap] = rows[0].shares([1.0, 1.3], gap);
        self.fx_on(fx, on);
        self.fx_tap(fx, tap);
        self.fx_kind(fx, rows[1].shares([1.0, 2.0, 1.0], gap));
        let [shorter, beats, longer, level] = rows[2].shares([1.0, 1.0, 1.0, 1.0], gap);
        self.fx_beats(fx, [shorter, beats, longer]);
        self.small_knob(level, fx.level, fx_ink(fx), Slider::FxLevel);
        self.fx_targets(fx, rows[3].shares([1.0, 1.0, 1.3], gap));
    }

    /// The beat FX, across the screen over the decks.
    pub fn touch_fx(&mut self, fx: &FxSnapshot, area: Area) {
        if area.height <= 0.0 {
            return;
        }
        self.panel(area);
        let gap = self.px(8.0);
        let inner = area.inset(self.px(7.0));
        let [
            on,
            less,
            kind,
            more,
            shorter,
            beats,
            longer,
            a,
            b,
            main,
            level,
            tap,
        ] = inner.shares(
            [1.5, 0.8, 1.8, 0.8, 0.8, 0.9, 0.8, 0.9, 0.9, 1.1, 1.0, 1.3],
            gap,
        );
        self.fx_on(fx, on);
        self.fx_kind(fx, [less, kind, more]);
        self.fx_beats(fx, [shorter, beats, longer]);
        self.fx_targets(fx, [a, b, main]);
        self.small_knob(level, fx.level, fx_ink(fx), Slider::FxLevel);
        self.fx_tap(fx, tap);
    }

    fn fx_on(&mut self, fx: &FxSnapshot, area: Area) {
        let label = match fx.on {
            true => "FX on",
            false => "FX off",
        };
        let action = UiAction::Fx(FxControl::ToggleOn);
        self.button(area, label, fx.on, fx_ink(fx), action);
    }

    fn fx_kind(&mut self, fx: &FxSnapshot, [less, kind, more]: [Area; 3]) {
        let step = |by| UiAction::Fx(FxControl::StepKind(by));
        self.icon_button(less, Icon::Left, false, th().text, step(-1));
        self.well(kind);
        self.bold(kind, fx.kind.label(), 14.0, fx_ink(fx), Align::Center);
        self.hit(kind, super::Control::Button(step(1)));
        self.icon_button(more, Icon::Right, false, th().text, step(1));
    }

    fn fx_beats(&mut self, fx: &FxSnapshot, [shorter, beats, longer]: [Area; 3]) {
        let step = |by| UiAction::Fx(FxControl::StepBeats(by));
        self.icon_button(shorter, Icon::Left, false, th().text, step(-1));
        let ink = th().text;
        self.bold(beats, beats_label(fx.beats), 14.0, ink, Align::Center);
        self.icon_button(longer, Icon::Right, false, th().text, step(1));
    }

    fn fx_targets(&mut self, fx: &FxSnapshot, cells: [Area; 3]) {
        let targets = [
            ("A", FxTarget::Deck(DeckId::A), th().decks[0]),
            ("B", FxTarget::Deck(DeckId::B), th().decks[1]),
            ("Main", FxTarget::Main, th().text),
        ];
        for (cell, (label, target, color)) in cells.into_iter().zip(targets) {
            let action = UiAction::Fx(FxControl::SetTarget(target));
            self.button(cell, label, fx.target == target, color, action);
        }
    }

    /// TAP with the FX tempo; once tapped, the tempo goes back to following the decks.
    fn fx_tap(&mut self, fx: &FxSnapshot, area: Area) {
        let [tap, bpm] = area.shares([1.3, 1.0], self.px(3.0));
        let cue = th().cue;
        self.button(tap, "Tap", fx.tapped, cue, UiAction::Fx(FxControl::Tap));
        let ink = match fx.tapped {
            true => th().cue,
            false => th().soft_text,
        };
        self.bold(bpm, format!("{:.0}", fx.bpm), 12.0, ink, Align::Center);
        if fx.tapped {
            let action = UiAction::Fx(FxControl::AutoTempo);
            self.hit(bpm, super::Control::Button(action));
        }
    }

    /// A phone's mixer: the faders beside the waveforms, the crossfader under them.
    fn phone_mixer(&mut self, v: &MixerView<'_>) {
        let gap = self.px(6.0);
        let (above, row) = v.area.split_bottom(self.px(PHONE_CROSSFADER), gap);
        if v.state.master.crossfader_on {
            self.panel(row);
            self.crossfader_row(v, row.inset_x(gap));
        }
        let w = self.px(PHONE_FADER);
        let (a, rest) = above.split_left(w, gap);
        let (b, _) = rest.split_right(w, gap);
        self.panel(a);
        self.panel(b);
        self.touch_channel(v, DeckId::A, a);
        self.touch_channel(v, DeckId::B, b);
    }

    fn crossfader_row(&mut self, v: &MixerView<'_>, row: Area) {
        let label_w = self.px(16.0);
        let (from, middle) = row.split_left(label_w, 0.0);
        let (to, row) = middle.split_right(label_w, 0.0);
        let [left, right] = [th().decks[0], th().decks[1]];
        self.bold(from, "A", 12.0, left, Align::Center);
        self.bold(to, "B", 12.0, right, Align::Center);
        let color = th().text;
        let value = v.state.master.crossfader;
        self.horizontal_fader(row, value, color, Slider::Crossfader);
    }

    pub fn touch_mixer(&mut self, v: &MixerView<'_>, t: TouchAreas) {
        if t.phone {
            self.phone_mixer(v);
            return;
        }
        self.panel(v.area);
        let gap = self.px(6.0);
        let mut inner = v.area.inset(self.px(8.0));
        if v.state.master.crossfader_on {
            let (above, row) = inner.split_bottom(self.px(52.0), gap);
            self.crossfader_row(v, row);
            inner = above;
        }
        let [eq_a, a, centre, b, eq_b] = inner.shares([1.0, 1.0, 1.0, 1.0, 1.0], gap);
        for (deck, eq, channel) in [(DeckId::A, eq_a, a), (DeckId::B, eq_b, b)] {
            let h = eq.height / 5.0;
            for (i, knob) in eq_knobs(deck, v).into_iter().enumerate() {
                let y = eq.y + h * i as f32;
                let cell = Area::new(eq.x, y, eq.width, h - self.px(4.0));
                let (label, value, color, slider) = knob;
                self.knob(cell, label, value, true, color, slider);
            }
            self.touch_channel(v, deck, channel);
        }
        self.touch_master(v, centre);
    }

    /// Fader with the deck's meter inside it, over the headphone cue.
    fn touch_channel(&mut self, v: &MixerView<'_>, deck: DeckId, area: Area) {
        let ch = v.state.channel(deck);
        let color = th().decks[deck.index()];
        let (column, cue) = area.split_bottom(self.px(44.0).min(area.height * 0.28), self.px(4.0));
        self.tiered(Tier::Quiet, |p| {
            p.button(cue, "Cue", ch.pfl, th().cue, UiAction::Pfl(deck))
        });
        let (letter, column) = column.split_top(self.px(16.0), self.px(2.0));
        self.bold(letter, deck_letter(deck), 12.0, color, Align::Center);
        let meter_w = self.px(6.0);
        let gap = self.px(4.0);
        let (meter, fader) = match deck.is_left() {
            true => column.split_right(meter_w, gap),
            false => column.split_left(meter_w, gap),
        };
        self.meter(meter, v.meters[deck.index()]);
        let slider = Slider::Fader(deck);
        self.fader(
            fader,
            ch.fader,
            false,
            false,
            th().soft_text.with_alpha(0.45),
            slider,
        );
    }

    fn touch_master(&mut self, v: &MixerView<'_>, area: Area) {
        let m = &v.state.master;
        let gap = self.px(4.0);
        let (column, split) = area.split_bottom(self.px(44.0).min(area.height * 0.28), gap);
        let action = UiAction::SplitCue;
        self.tiered(Tier::Quiet, |p| {
            p.button(split, "Split", m.split_cue, th().cue, action)
        });
        let h = (column.height * 0.25).min(self.px(82.0));
        let (column, mix) = column.split_bottom(h, gap);
        let (column, phones) = column.split_bottom(h, gap);
        let (main, meter) = column.split_top(h, gap);
        let ink = th().text;
        self.knob(main, "Main", m.main_level, false, ink, Slider::Main);
        self.knob(phones, "Phones", m.phones_level, false, ink, Slider::Phones);
        self.knob(mix, "Cue mix", m.cue_mix, false, th().cue, Slider::CueMix);
        let w = self.px(8.0);
        let x = meter.centre_x() - w / 2.0;
        let meter = Area::new(x, meter.y, w, meter.height);
        self.meter(meter, v.meters[MAIN_METER]);
    }
}

pub(super) fn fx_ink(fx: &FxSnapshot) -> dj_ui::Color {
    match fx.kind.has_tail() {
        true => th().echo,
        false => th().filter,
    }
}

/// Label, value, colour and control of a channel's knobs, top to bottom.
fn eq_knobs(deck: DeckId, v: &MixerView<'_>) -> [(&'static str, f32, dj_ui::Color, Slider); 5] {
    let ch = v.state.channel(deck);
    // Neutral: the arc shows the value; the deck's colour is for its edge.
    let color = th().text;
    let filter = (ch.filter + 1.0) / 2.0;
    [
        ("Trim", ch.trim, th().text, Slider::Trim(deck)),
        ("High", ch.eq[2], color, Slider::Eq(deck, 2)),
        ("Mid", ch.eq[1], color, Slider::Eq(deck, 1)),
        ("Low", ch.eq[0], color, Slider::Eq(deck, 0)),
        ("Filter", filter, th().filter, Slider::Filter(deck)),
    ]
}
