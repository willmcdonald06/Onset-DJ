// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! A deck's panel under the waveforms: track header, overview, transport, loops, pads
//! and the tempo fader.

use dj_analysis::{Key as MusicalKey, KeyNotation, Phrase, TrackAnalysis};
use dj_engine::{
    DeckAction, DeckId, DeckSnapshot, HotCue, SAMPLER_SLOTS, STEM_COUNT, SampleMode,
    SamplerSnapshot, Stem, StemData, TempoRange, Transport,
};
use dj_loader::TrackInfo;
use dj_ui::{Align, Rect, WaveformStyle};

use super::layout::Area;
use super::look::{self, space, text};
use super::painter::{Icon, Painter, Tier, ink_on};
use super::theme::*;
use super::{
    Control, GridEdit, JUMP_PADS, KEY_NUDGE, LOOP_PADS, PadMode, PadState, ROLL_PADS, Slider,
    TEMPO_FINE, UiAction, clock, stem_pad,
};

/// A deck's key as shown in its header.
#[derive(Debug, Clone, Copy)]
pub struct KeyDisplay {
    /// The key you hear (moved by the tempo when key lock is off).
    pub key: MusicalKey,
    /// Semitones the tempo moved it.
    pub shift: i32,
    /// Mixes harmonically with the other deck's key.
    pub compatible: bool,
}

/// What a deck panel draws.
pub struct DeckView<'a> {
    pub deck: DeckId,
    pub area: Area,
    pub d: &'a DeckSnapshot,
    pub info: Option<&'a TrackInfo>,
    pub analysis: Option<&'a TrackAnalysis>,
    /// The track's phrases (empty until it has a grid).
    pub phrases: &'a [Phrase],
    pub selected: bool,
    pub sample_rate: u32,
    pub key: Option<KeyDisplay>,
    pub notation: KeyNotation,
    pub pads: PadState,
    /// Length of the next auto loop, in beats.
    pub loop_beats: f32,
    pub style: WaveformStyle,
    pub sampler: &'a SamplerSnapshot,
    pub sample_names: &'a [Option<String>; SAMPLER_SLOTS],
    /// The track's stems so far, while they are being separated.
    pub stems_coming: Option<&'a StemData>,
    /// Its cover art, once read.
    pub art: Option<std::sync::Arc<dj_ui::Image>>,
}

impl DeckView<'_> {
    pub fn bpm_text(&self) -> String {
        match (
            self.d.bpm(self.sample_rate),
            self.analysis.and_then(TrackAnalysis::kick_bpm),
        ) {
            (Some(bpm), _) => format!("{bpm:.2}"),
            // No trusted grid: a rough figure from the kicks.
            (None, Some(bpm)) => format!("~{:.1}", bpm * self.d.tempo_rate as f64),
            (None, None) => "—".to_string(),
        }
    }
}

/// Rows of deck controls narrower than this (logical pixels) are drawn compactly.
const NARROW: f32 = 400.0;

impl Painter {
    pub fn deck_panel(&mut self, v: DeckView<'_>) {
        self.deck_frame(v.area, v.deck, v.selected);
        let pad = self.px(space::INSET);
        let gap = self.px(space::ROW);
        let inner = v.area.inset(pad);
        let (header, rest) = inner.split_top(self.px(40.0), gap);
        self.deck_header(&v, header);
        // Fixed heights for the controls and the slim pads; the overview takes what is
        // left, so a taller window gives the waveform the room, not the buttons.
        let controls_h = self.px(60.0);
        let tabs_h = self.px(18.0);
        let min_pads = self.px(36.0);
        let below = controls_h + tabs_h + min_pads + gap * 2.0 + self.px(4.0);
        let overview_h = (rest.height - below - gap * 1.5).clamp(self.px(34.0), self.px(96.0));
        let (overview, rest) = rest.split_top(overview_h, gap * 1.5);
        self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(&v, overview);

        // Tempo fader on the outer edge: deck A's left, deck B's right.
        let tempo_w = self.px(36.0);
        let (tempo, controls) = match v.deck.is_left() {
            true => rest.split_left(tempo_w, gap * 1.5),
            false => rest.split_right(tempo_w, gap * 1.5),
        };
        self.tempo_column(&v, tempo);
        let (block, rest) = controls.split_top(controls_h, gap * 2.0);
        self.controls_block(&v, block);
        let (tabs, pads) = rest.split_top(tabs_h, self.px(4.0));
        self.pad_tabs(&v, tabs);
        // Pads stay slim even in a tall panel.
        let (pads, _) = pads.split_top(pads.height.min(self.px(60.0)), 0.0);
        self.pads(&v, pads);
    }

    /// The four-deck layout's deck: the header and overview, one row of transport
    /// and loop buttons, then the pad tabs and pads, with the tempo fader on the outer
    /// edge. The overview gives way first when the panel is short.
    pub fn deck_compact(&mut self, v: DeckView<'_>) {
        self.deck_frame(v.area, v.deck, v.selected);
        let gap = self.px(5.0);
        let inner = v.area.inset(self.px(6.0));
        let (header, mut rest) = inner.split_top(self.px(34.0), gap);
        self.deck_header(&v, header);
        if inner.height >= self.px(130.0) {
            let (overview, below) = rest.split_top(self.px(18.0), gap);
            self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
            self.stems_progress(&v, overview);
            rest = below;
        }
        let tempo_w = self.px(34.0);
        let (tempo, controls) = match v.deck.is_left() {
            true => rest.split_left(tempo_w, gap * 1.5),
            false => rest.split_right(tempo_w, gap * 1.5),
        };
        self.tempo_column(&v, tempo);
        let (transport, rest) = controls.split_top(self.px(30.0), gap);
        self.compact_row(&v, transport);
        let (tabs, pads) = rest.split_top(self.px(14.0), self.px(3.0));
        self.pad_tabs(&v, tabs);
        if pads.height >= self.px(12.0) {
            self.pads(&v, pads);
        }
    }

    /// PLAY and CUE round, then sync and key lock, the loop, and slip and reverse as
    /// text if they fit.
    fn compact_row(&mut self, v: &DeckView<'_>, area: Area) {
        let d = v.d;
        let deck = v.deck;
        let color = th().decks[deck.index()];
        let gap = self.px(6.0);
        let playing = d.transport.is_moving();
        let cue_lit = d.track.is_some()
            && (d.transport == Transport::CuePreview || (!playing && d.position == d.cue));
        let (play, rest) = area.split_left(area.height, gap);
        let icon = match playing {
            true => Icon::Pause,
            false => Icon::Play,
        };
        self.round_icon_button(
            play,
            icon,
            playing,
            th().play,
            UiAction::Deck(deck, DeckAction::PlayPause),
        );
        let (cue, rest) = rest.split_left(area.height, gap * 2.0);
        self.round_button(cue, "Cue", cue_lit, th().cue, UiAction::Cue(deck));
        let line = Area::new(
            rest.x,
            rest.y + (rest.height - self.px(24.0)) / 2.0,
            rest.width,
            self.px(24.0),
        );
        let sync_label = match d.sync_master && d.sync_lock {
            true => "Master",
            false => "Sync",
        };
        let (sync_key, rest) = line.split_left(self.px(96.0), gap);
        self.segmented(sync_key, |p| {
            let (sync, key) = sync_key.split_left(sync_key.width * 0.56, 0.0);
            p.button(sync, sync_label, d.sync_lock, color, UiAction::Sync(deck));
            p.button(
                key,
                "Key",
                d.key_lock,
                th().key_lock,
                UiAction::Deck(deck, DeckAction::ToggleKeyLock),
            );
        });
        let loop_w = self.px(110.0);
        if rest.width < loop_w {
            return;
        }
        let beats = match d.loop_active {
            true => d
                .loop_region
                .zip(d.grid)
                .map(|(r, g)| (r.len() / g.period) as f32)
                .unwrap_or(v.loop_beats),
            false => v.loop_beats,
        };
        let (looping, rest) = rest.split_left(loop_w, gap);
        self.segmented(looping, |p| {
            let step = looping.width * 0.22;
            let (halve, rest) = looping.split_left(step, 0.0);
            let (size, double) = rest.split_left(rest.width - step, 0.0);
            p.icon_button(
                halve,
                Icon::Left,
                false,
                th().text,
                UiAction::LoopSize(deck, 0.5),
            );
            let label = format!("Loop {}", beats_label(beats));
            p.button(
                size,
                &label,
                d.loop_active,
                th().loops,
                UiAction::AutoLoop(deck),
            );
            p.icon_button(
                double,
                Icon::Right,
                false,
                th().text,
                UiAction::LoopSize(deck, 2.0),
            );
        });
        if rest.width >= self.px(80.0) {
            let (slip, reverse) = rest.split_left(self.px(40.0), 0.0);
            let (reverse, _) = reverse.split_left(self.px(40.0), 0.0);
            self.tiered(Tier::Quiet, |p| {
                p.button(
                    slip,
                    "Slip",
                    d.slip_mode,
                    th().filter,
                    UiAction::Deck(deck, DeckAction::ToggleSlipMode),
                );
                p.button(
                    reverse,
                    "Rev",
                    d.reverse,
                    th().warning,
                    UiAction::Deck(deck, DeckAction::ToggleReverse),
                );
            });
        }
    }

    /// Browse mode's slim deck: the header and the overview, no controls.
    pub fn deck_strip(&mut self, v: DeckView<'_>) {
        self.deck_frame(v.area, v.deck, v.selected);
        let gap = self.px(6.0);
        let inner = v.area.inset(self.px(space::INSET));
        let (header, rest) = inner.split_top(self.px(40.0), gap);
        self.deck_header(&v, header);
        self.overview(v.deck, rest, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(&v, rest);
    }

    /// A deck's panel, with its colour along the top edge: full strength on the deck
    /// that takes the keyboard, faint on the others.
    pub(super) fn deck_frame(&mut self, area: Area, deck: DeckId, selected: bool) {
        self.panel(area);
        let color = th().decks[deck.index()];
        let inset = self.px(look::look().panel_radius);
        let (h, color) = match selected {
            true => (self.px(2.0), color),
            false => (self.px(1.0), color.with_alpha(0.4)),
        };
        self.rounded(
            Area::new(area.x + inset, area.y, area.width - 2.0 * inset, h),
            h / 2.0,
            color,
        );
    }

    fn deck_header(&mut self, v: &DeckView<'_>, area: Area) {
        let color = th().decks[v.deck.index()];
        let d = v.d;
        // No letter: the deck's colour (the panel's top edge, its waveform's tab) says
        // which deck it is. A click anywhere on the header selects it.
        self.hit(area, Control::Button(UiAction::Select(v.deck)));
        let rest = area;
        // The cover, when a track is loaded.
        let rest = match rest.width > self.px(260.0) {
            true => {
                let (cover, after) = rest.split_left(area.height, self.px(10.0));
                self.art(cover, v.art.as_ref(), 4.0);
                after
            }
            false => rest,
        };

        // Right: key, BPM and time, each a big figure over a small one.
        let (time, rest) = rest.split_right(self.px(82.0), self.px(10.0));
        let (bpm, rest) = rest.split_right(self.px(76.0), self.px(10.0));
        let (key, title) = rest.split_right(self.px(46.0), self.px(10.0));
        let (big, small) = (text::FIGURE, text::LABEL - 0.5);
        let (top, bottom) = time.split_top(time.height * 0.62, 0.0);
        if d.track.is_some() {
            let remaining = clock(d.length.saturating_sub(d.position), v.sample_rate);
            self.bold(top, format!("-{remaining}"), big, th().text, Align::Right);
            self.label(
                bottom,
                clock(d.position, v.sample_rate),
                small,
                th().soft_text,
                Align::Right,
            );
        }

        let (top, bottom) = bpm.split_top(bpm.height * 0.62, 0.0);
        let bpm_color = match d.sync_master {
            true => color,
            false => th().text,
        };
        if d.track.is_some() {
            self.bold(top, v.bpm_text(), big, bpm_color, Align::Right);
        }
        let range = match d.tempo_range {
            TempoRange::Percent8 => "8",
            TempoRange::Percent16 => "16",
            TempoRange::Percent50 => "50",
        };
        let tempo = (d.tempo_rate - 1.0) * 100.0;
        self.label(
            bottom,
            format!("{tempo:+.2}%  ±{range}"),
            small,
            th().soft_text,
            Align::Right,
        );

        // The key as a figure in its colour, like BPM and time beside it; a green dot
        // when it mixes with the other deck.
        if let Some(k) = v.key {
            let (chip, _) = key.split_top(key.height * 0.62, 0.0);
            // Toned towards the text colour: at figure size the full colour shouts.
            let ink = mix(readable(key_color(k.key)), th().text, 0.3);
            self.bold(chip, k.key.name(v.notation), big, ink, Align::Right);
            if k.compatible {
                let d = self.px(6.0);
                let dot = Area::new(key.x - self.px(2.0), chip.y + (chip.height - d) / 2.0, d, d);
                self.rounded(dot, d / 2.0, th().play);
            }
            let below = Area::new(
                key.x,
                chip.bottom(),
                key.width,
                key.bottom() - chip.bottom(),
            );
            let note = match (k.shift, d.key_lock) {
                (_, true) => "Lock".to_string(),
                (0, false) => String::new(),
                (shift, false) => format!("{shift:+}"),
            };
            self.label(below, note, small, th().soft_text, Align::Right);
        }

        // Title over artist.
        let (top, bottom) = title.split_top(title.height * 0.55, 0.0);
        match (d.track, v.info) {
            (None, _) => {
                self.label(top, "No track", text::TITLE, th().soft_text, Align::Left);
                let hint = format!(
                    "Load {} in the library, or drop a file here",
                    super::waves::deck_letter(v.deck)
                );
                self.label(bottom, hint, text::BODY - 0.5, th().dim_text, Align::Left);
            }
            (Some(_), None) => {
                self.label(top, "Loading…", text::TITLE, th().soft_text, Align::Left)
            }
            (Some(_), Some(info)) => {
                self.bold(top, info.title.clone(), text::TITLE, th().text, Align::Left);
                if let Some(artist) = &info.artist {
                    self.label(
                        bottom,
                        artist.clone(),
                        text::BODY - 0.5,
                        th().soft_text,
                        Align::Left,
                    );
                }
            }
        }
    }

    /// The deck's controls, in three tiers: PLAY and CUE as large round buttons at
    /// the left; then two lines of segmented groups (sync and key lock, bend and fine
    /// tempo; the loop) with the rarer actions as plain text at the end of the second.
    fn controls_block(&mut self, v: &DeckView<'_>, area: Area) {
        let d = v.d;
        let deck = v.deck;
        let color = th().decks[deck.index()];
        let gap = self.px(8.0);
        let playing = d.transport.is_moving();
        let cue_lit = d.track.is_some()
            && (d.transport == Transport::CuePreview || (!playing && d.position == d.cue));
        let narrow = area.width < self.px(NARROW - 40.0);

        let round = area.height;
        let (play, rest) = area.split_left(round, gap);
        let icon = match playing {
            true => Icon::Pause,
            false => Icon::Play,
        };
        self.round_icon_button(
            play,
            icon,
            playing,
            th().play,
            UiAction::Deck(deck, DeckAction::PlayPause),
        );
        let (cue, rest) = rest.split_left(round, self.px(14.0));
        self.round_button(cue, "Cue", cue_lit, th().cue, UiAction::Cue(deck));

        let line_h = self.px(26.0);
        let between = (rest.height - 2.0 * line_h).max(0.0);
        let (top, rest) = rest.split_top(line_h, between);
        let (bottom, _) = rest.split_top(line_h, 0.0);

        // Top line: sync and key lock; bend and fine tempo at the right.
        let sync_label = match d.sync_master && d.sync_lock {
            true => "Master",
            false => "Sync",
        };
        let seg = |p: &Painter, w: f32| p.px(w);
        let (sync_key, rest) = top.split_left(seg(self, 112.0), gap);
        self.segmented(sync_key, |p| {
            let (sync, key) = sync_key.split_left(sync_key.width * 0.55, 0.0);
            p.button(sync, sync_label, d.sync_lock, color, UiAction::Sync(deck));
            p.button(
                key,
                "Key",
                d.key_lock,
                th().key_lock,
                UiAction::Deck(deck, DeckAction::ToggleKeyLock),
            );
        });
        let steps = match narrow {
            true => 2,
            false => 4,
        };
        let step_w = self.px(26.0);
        let bend_w = (step_w * steps as f32).min(rest.width);
        let (bend, _) = rest.split_right(bend_w, 0.0);
        self.segmented(bend, |p| {
            let mut cells = bend.columns(steps, 0.0);
            let actions = [
                (Some(Icon::Left), "", UiAction::Nudge(deck, -KEY_NUDGE)),
                (Some(Icon::Right), "", UiAction::Nudge(deck, KEY_NUDGE)),
                (None, "−", UiAction::Tempo(deck, -TEMPO_FINE)),
                (None, "+", UiAction::Tempo(deck, TEMPO_FINE)),
            ];
            for (icon, label, action) in actions.into_iter().take(steps) {
                let Some(cell) = cells.next() else { break };
                match icon {
                    Some(icon) => p.icon_button(cell, icon, false, th().text, action),
                    None => p.button(cell, label, false, th().text, action),
                }
            }
        });

        // Bottom line: the loop (in, out, halve, length, double), then the rarer
        // actions as text.
        let beats = match d.loop_active {
            true => d
                .loop_region
                .zip(d.grid)
                .map(|(r, g)| (r.len() / g.period) as f32)
                .unwrap_or(v.loop_beats),
            false => v.loop_beats,
        };
        // A narrow deck gives the loop the whole line; slip and reverse go up beside
        // sync, if there is room between it and the bend buttons.
        let narrow_loop = bottom.width < self.px(230.0);
        let loop_w = match narrow_loop {
            true => bottom.width,
            false => self.px(196.0).min(bottom.width * 0.62),
        };
        let (looping, rest) = bottom.split_left(loop_w, gap);
        let rest = match narrow_loop {
            true => {
                let left = sync_key.right() + gap;
                Area::new(left, top.y, (bend.x - gap - left).max(0.0), top.height)
            }
            false => rest,
        };
        self.segmented(looping, |p| {
            let unit = looping.width / 7.0;
            let (loop_in, rest) = looping.split_left(unit * 1.2, 0.0);
            let (loop_out, rest) = rest.split_left(unit * 1.4, 0.0);
            let (halve, rest) = rest.split_left(unit, 0.0);
            let (size, double) = rest.split_left(rest.width - unit, 0.0);
            p.button(
                loop_in,
                "In",
                d.loop_in.is_some(),
                th().loops,
                UiAction::Deck(deck, DeckAction::LoopIn),
            );
            p.button(
                loop_out,
                "Out",
                false,
                th().loops,
                UiAction::Deck(deck, DeckAction::LoopOut),
            );
            p.icon_button(
                halve,
                Icon::Left,
                false,
                th().text,
                UiAction::LoopSize(deck, 0.5),
            );
            let label = format!("Loop {}", beats_label(beats));
            p.button(
                size,
                &label,
                d.loop_active,
                th().loops,
                UiAction::AutoLoop(deck),
            );
            p.icon_button(
                double,
                Icon::Right,
                false,
                th().text,
                UiAction::LoopSize(deck, 2.0),
            );
        });
        let mut texts: Vec<(&str, bool, dj_ui::Color, UiAction)> = vec![
            (
                "Slip",
                d.slip_mode,
                th().filter,
                UiAction::Deck(deck, DeckAction::ToggleSlipMode),
            ),
            (
                "Rev",
                d.reverse,
                th().warning,
                UiAction::Deck(deck, DeckAction::ToggleReverse),
            ),
        ];
        if rest.width >= self.px(150.0) {
            texts.insert(
                0,
                (
                    "Reloop",
                    false,
                    th().loops,
                    UiAction::Deck(deck, DeckAction::ReloopExit),
                ),
            );
        }
        // Fixed widths, right-aligned under the bend buttons: two tidy columns rather
        // than labels spread over whatever width is left.
        let n = texts.len();
        let text_w = self.px(54.0);
        if rest.width < self.px(36.0) * n as f32 {
            return;
        }
        let total = (text_w * n as f32).min(rest.width);
        let (row, _) = rest.split_right(total, 0.0);
        self.tiered(Tier::Quiet, |p| {
            for (cell, (label, on, c, action)) in row.columns(n, 0.0).zip(texts) {
                p.button(cell, label, on, c, action);
            }
        });
    }

    fn pad_tabs(&mut self, v: &DeckView<'_>, area: Area) {
        let color = th().decks[v.deck.index()];
        let modes = [
            ("Hot cues", PadMode::HotCue),
            ("Loop", PadMode::Loop),
            ("Roll", PadMode::Roll),
            ("Jump", PadMode::Jump),
            ("Grid", PadMode::Grid),
            ("Stems", PadMode::Stems),
            ("Sampler", PadMode::Sampler),
        ];
        let mut x = area.x;
        for (label, mode) in modes {
            // As wide as the label, plus a gap.
            let tab_w = self.px(label.len() as f32 * 5.6 + 14.0);
            let tab = Area::new(x, area.y, tab_w, area.height);
            let active = v.pads.mode == mode;
            let ink = match (active, self.hovered(tab)) {
                (true, _) | (false, true) => th().text,
                (false, false) => th().soft_text,
            };
            match active {
                true => self.bold(tab, label, text::LABEL, ink, Align::Left),
                false => self.label(tab, label, text::LABEL, ink, Align::Left),
            }
            if active {
                let w = self.px(label.len() as f32 * 5.4);
                self.fill(
                    Area::new(tab.x, tab.bottom() - self.px(2.0), w, self.px(2.0)),
                    color,
                );
            }
            self.hit(tab, Control::Button(UiAction::PadMode(v.deck, mode)));
            x += tab_w;
        }
        let mut right = area;
        if v.pads.mode == PadMode::Sampler {
            self.sampler_controls(v, area, x);
            return;
        }
        if v.pads.mode == PadMode::HotCue && area.right() - self.px(72.0) >= x {
            let (delete, rest) = area.split_right(self.px(64.0), self.px(8.0));
            right = rest;
            let label = match v.pads.delete_armed {
                true => "Tap a cue",
                false => "Delete",
            };
            self.tiered(Tier::Quiet, |p| {
                p.button(
                    delete,
                    label,
                    v.pads.delete_armed,
                    th().danger,
                    UiAction::DeleteArm(v.deck),
                );
            });
        }
        self.stem_chips(v, right, x);
    }

    /// Sampler pad `i`: the sample's name and play mode, lit while it plays, with a
    /// line showing how far through it is. Empty pads say LOAD.
    fn sampler_pad(&mut self, v: &DeckView<'_>, pad: Area, i: usize) {
        let slot = v.sampler.slots[i];
        let action = UiAction::SamplerPad(v.deck, i);
        let Some(name) = v.sample_names[i]
            .as_deref()
            .filter(|_| slot.sample.is_some())
        else {
            self.tinted_button(pad, "", false, th().dim_text, action);
            let caption = Area::new(
                pad.x,
                pad.bottom() - self.px(15.0),
                pad.width,
                self.px(11.0),
            );
            self.label(caption, "Load", 7.0, th().dim_text, Align::Center);
            return;
        };
        let color = match slot.mode {
            SampleMode::OneShot => th().cue,
            SampleMode::Gated => th().filter,
            SampleMode::Loop => th().loops,
        };
        let lit = slot.playing || slot.waiting;
        // The tinted button draws the body; the name goes on top, smaller, so more of it
        // fits.
        self.tinted_button(pad, "", lit, color, action);
        let ink = match lit {
            true => ink_on(color),
            false => color,
        };
        let short: String = name.chars().take(8).collect();
        let name_area = Area::new(pad.x, pad.y, pad.width, pad.height - self.px(12.0));
        self.bold(
            name_area.inset_x(self.px(3.0)),
            short,
            8.5,
            ink,
            Align::Center,
        );
        let caption = Area::new(
            pad.x,
            pad.bottom() - self.px(15.0),
            pad.width,
            self.px(11.0),
        );
        let soft = match lit {
            true => ink,
            false => th().soft_text,
        };
        let mode = match slot.waiting {
            true => "Wait",
            false => slot.mode.label(),
        };
        self.label(caption, mode, 7.0, soft, Align::Center);
        if slot.playing {
            let w = (pad.width - self.px(6.0)) * slot.progress.clamp(0.0, 1.0);
            self.fill(
                Area::new(
                    pad.x + self.px(3.0),
                    pad.bottom() - self.px(3.0),
                    w,
                    self.px(2.0),
                ),
                ink,
            );
        }
    }

    /// In SAMPLER mode, at the right of the tabs: the level, SYNC, MODE and DELETE.
    fn sampler_controls(&mut self, v: &DeckView<'_>, area: Area, min_x: f32) {
        let tier = match self.touch {
            true => Tier::Plain,
            false => Tier::Quiet,
        };
        self.tiered(tier, |p| p.sampler_controls_in(v, area, min_x));
    }

    fn sampler_controls_in(&mut self, v: &DeckView<'_>, area: Area, min_x: f32) {
        let gap = self.px(4.0);
        let needed = self.px(48.0 + 42.0 + 36.0 + 18.0) + gap * 3.0;
        if area.right() - needed < min_x {
            return;
        }
        let (delete, rest) = area.split_right(self.px(48.0), gap);
        let label = match v.pads.delete_armed {
            true => "Pad?",
            false => "Delete",
        };
        self.button(
            delete,
            label,
            v.pads.delete_armed,
            th().danger,
            UiAction::DeleteArm(v.deck),
        );
        let (mode, rest) = rest.split_right(self.px(42.0), gap);
        let label = match v.pads.mode_armed {
            true => "Pad?",
            false => "Mode",
        };
        self.button(
            mode,
            label,
            v.pads.mode_armed,
            th().cue,
            UiAction::SamplerModeArm(v.deck),
        );
        let (sync, rest) = rest.split_right(self.px(36.0), gap);
        self.button(
            sync,
            "Sync",
            v.sampler.sync,
            th().play,
            UiAction::SamplerSync,
        );
        let (level, _) = rest.split_right(self.px(18.0), 0.0);
        self.small_knob(level, v.sampler.level, th().text, Slider::SamplerLevel);
    }

    /// One small chip per stem at the right of `area` (left of `min_x` is taken):
    /// lit while the stem plays, dark while muted; click to toggle. Hidden when the
    /// track has no stems.
    fn stem_chips(&mut self, v: &DeckView<'_>, area: Area, min_x: f32) {
        let stems = v.d.stems;
        if !stems.available {
            return;
        }
        // Text actions, lit in their stem's colour while playing; the short names
        // where they fit, else the letters.
        let short = area.right() - self.px(36.0) * STEM_COUNT as f32 >= min_x + self.px(8.0);
        let cell_w = match short {
            true => self.px(36.0),
            false => self.px(16.0),
        };
        let width = cell_w * STEM_COUNT as f32;
        if area.right() - width < min_x {
            return;
        }
        let mut x = area.right() - width;
        self.tiered(Tier::Quiet, |p| {
            for (stem, name) in Stem::ALL.into_iter().zip(STEM_PAD_LABELS) {
                let cell = Area::new(x, area.y, cell_w, area.height);
                let playing = !stems.muted[stem.index()];
                let label = match short {
                    true => name,
                    false => &stem.label()[..1],
                };
                p.button(
                    cell,
                    label,
                    playing,
                    th().stems[stem.index()],
                    UiAction::Deck(v.deck, DeckAction::ToggleStem(stem)),
                );
                x += cell_w;
            }
        });
    }

    /// Along the bottom of the overview, which parts of the track have stems so far.
    pub(super) fn stems_progress(&mut self, v: &DeckView<'_>, area: Area) {
        let Some(stems) = v.stems_coming else {
            return;
        };
        if v.d.track.is_none() || v.d.length == 0 {
            return;
        }
        let chunk = stems.chunk_frames() as f32 / v.d.length as f32 * area.width;
        let height = self.px(3.0);
        for (i, filled) in stems.filled().enumerate() {
            let x = area.x + chunk * i as f32;
            let width = chunk.min(area.right() - x);
            if filled && width > 0.0 {
                let color = th().stems[Stem::Vocals.index()];
                self.overlay(Rect::new(x, area.bottom() - height, width, height, color));
            }
        }
    }

    fn pads(&mut self, v: &DeckView<'_>, area: Area) {
        self.tiered(Tier::Pad, |p| {
            for (i, pad) in area.columns(8, p.px(space::GAP)).enumerate() {
                p.pad(v, pad, i);
            }
        });
    }

    /// Pad `i`, whatever it does in the deck's mode.
    pub(super) fn pad(&mut self, v: &DeckView<'_>, pad: Area, i: usize) {
        let d = v.d;
        let deck = v.deck;
        // Under the pad's button, for MIDI learn.
        self.hit(pad, Control::Pad(deck, i));
        match v.pads.mode {
            PadMode::HotCue => {
                let cue = d.hot_cues[i];
                let label = match cue {
                    HotCue::Empty | HotCue::Point(_) => format!("{}", i + 1),
                    HotCue::Loop(_) => format!("{} LOOP", i + 1),
                };
                let color = self.cue_color(deck, i);
                let name = self.cue_labels[deck.index()][i].name.clone();
                let named = cue.is_set() && !name.is_empty();
                let number = match named {
                    true => "",
                    false => label.as_str(),
                };
                // Empty pads stay neutral: colour means a cue is there.
                self.button(pad, number, cue.is_set(), color, UiAction::HotCue(deck, i));
                if named {
                    // The number small at the top, the name under it.
                    let inner = pad.inset(self.px(4.0));
                    let (top, rest) = inner.split_top(inner.height * 0.4, 0.0);
                    let ink = self.lit_ink(color);
                    self.bold(top, &label, 9.0, ink, Align::Left);
                    self.bold(rest, name, 9.5, ink, Align::Left);
                }
            }
            PadMode::Loop => {
                let (label, beats) = LOOP_PADS[i];
                let on = d.loop_active
                    && !d.rolling
                    && d.loop_region
                        .zip(d.grid)
                        .is_some_and(|(r, g)| ((r.len() / g.period) as f32 - beats).abs() < 0.001);
                let action = UiAction::Deck(deck, DeckAction::BeatLoop { beats });
                self.button(pad, label, on, th().loops, action);
            }
            PadMode::Roll => {
                let (label, beats) = ROLL_PADS[i];
                let on = d.rolling
                    && d.loop_region.is_some_and(|r| {
                        d.grid
                            .is_some_and(|g| ((r.len() / g.period) as f32 - beats).abs() < 0.001)
                    });
                self.button(pad, label, on, th().loops, UiAction::Roll(deck, beats));
            }
            PadMode::Jump => {
                let (label, beats) = JUMP_PADS[i];
                self.button(
                    pad,
                    label,
                    false,
                    th().text,
                    UiAction::Deck(deck, DeckAction::BeatJump { beats }),
                );
            }
            PadMode::Grid => {
                let (label, edit) = GRID_PADS[i];
                let color = match edit {
                    GridEdit::Reset => th().danger,
                    _ => th().text,
                };
                self.tinted_button(pad, label, false, color, UiAction::Grid(deck, edit));
            }
            PadMode::Sampler => self.sampler_pad(v, pad, i),
            PadMode::Stems => {
                let stems = d.stems;
                let stem = Stem::ALL[i % STEM_COUNT];
                let color = th().stems[stem.index()];
                let playing = !stems.muted[stem.index()];
                let label = STEM_PAD_LABELS[stem.index()];
                let solo = i >= STEM_COUNT;
                let lit = match solo {
                    false => playing,
                    true => Stem::ALL
                        .iter()
                        .all(|&s| stems.muted[s.index()] == (s != stem)),
                };
                // Where there are no stems (yet) the pads stay live (mutes apply once
                // they come) but greyed.
                let color = match stems.ready {
                    true => color,
                    false => th().dim_text,
                };
                self.tinted_button(pad, label, lit && stems.ready, color, stem_pad(deck, i));
                if solo {
                    let caption = Area::new(
                        pad.x,
                        pad.bottom() - self.px(14.0),
                        pad.width,
                        self.px(12.0),
                    );
                    let ink = match lit && stems.ready {
                        true => self.lit_ink(color),
                        false => th().soft_text,
                    };
                    self.label(caption, "Solo", 7.5, ink, Align::Center);
                }
            }
        }
    }

    /// The tempo range (click to cycle) over a vertical tempo fader: up is slower, as
    /// on a CDJ.
    pub(super) fn tempo_column(&mut self, v: &DeckView<'_>, area: Area) {
        let deck = v.deck;
        let range = match v.d.tempo_range {
            TempoRange::Percent8 => "±8%",
            TempoRange::Percent16 => "±16%",
            TempoRange::Percent50 => "±50%",
        };
        let button_h = self.px(self.finger(18.0, 40.0));
        let (button, fader) = area.split_top(button_h, self.px(4.0));
        let tier = match self.touch {
            true => Tier::Plain,
            false => Tier::Quiet,
        };
        self.tiered(tier, |p| {
            p.button(
                button,
                range,
                false,
                th().text,
                UiAction::Deck(deck, DeckAction::CycleTempoRange),
            );
        });
        let value = (v.d.tempo_fader + 1.0) / 2.0;
        self.fader(
            fader,
            value,
            true,
            true,
            th().decks[deck.index()],
            Slider::Tempo(deck),
        );
    }
}

/// Stem names short enough for a pad.
const STEM_PAD_LABELS: [&str; STEM_COUNT] = ["Vox", "Mel", "Bass", "Drum"];

/// Grid pads: label and edit.
pub(super) const GRID_PADS: [(&str, GridEdit); 8] = [
    ("1 HERE", GridEdit::DownbeatHere),
    ("BEAT ›", GridEdit::NextBeat),
    ("½ BEAT", GridEdit::HalfBeat),
    ("‹ 2 ms", GridEdit::Nudge(-2.0)),
    ("2 ms ›", GridEdit::Nudge(2.0)),
    ("BPM ×2", GridEdit::Scale(2.0)),
    ("BPM ÷2", GridEdit::Scale(0.5)),
    ("Reset", GridEdit::Reset),
];

/// `1/4`, `1`, `16`…
pub fn beats_label(beats: f32) -> String {
    if beats == 0.75 {
        return "3/4".to_string();
    }
    match beats >= 1.0 {
        true => format!("{}", beats.round() as u32),
        false => format!("1/{}", (1.0 / beats).round() as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_lengths_read_as_fractions_or_whole_beats() {
        assert_eq!(beats_label(0.25), "1/4");
        assert_eq!(beats_label(0.03125), "1/32");
        assert_eq!(beats_label(1.0), "1");
        assert_eq!(beats_label(16.0), "16");
    }
}
