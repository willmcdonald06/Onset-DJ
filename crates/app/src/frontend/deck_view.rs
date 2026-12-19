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
use super::painter::{Icon, Painter, ink_on};
use super::theme::*;
use super::waves::deck_letter;
use super::{
    Control, GridEdit, JUMP_PADS, KEY_NUDGE, PadMode, PadState, ROLL_PADS, Slider, TEMPO_FINE,
    UiAction, clock, stem_pad,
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
}

/// Rows of deck controls narrower than this (logical pixels) are drawn compactly.
const NARROW: f32 = 400.0;

impl Painter {
    pub fn deck_panel(&mut self, v: DeckView<'_>) {
        self.panel(v.area);
        let pad = self.px(8.0);
        let gap = self.px(6.0);
        let inner = v.area.inset(pad);
        let (header, rest) = inner.split_top(self.px(40.0), gap);
        self.deck_header(&v, header);
        let (overview, rest) = rest.split_top(self.px(34.0), gap);
        self.overview(v.deck, overview, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(&v, overview);

        // Tempo fader on the outer edge: deck A's left, deck B's right.
        let tempo_w = self.px(40.0);
        let (tempo, controls) = match v.deck.is_left() {
            true => rest.split_left(tempo_w, gap * 1.5),
            false => rest.split_right(tempo_w, gap * 1.5),
        };
        self.tempo_column(&v, tempo);
        let (transport, rest) = controls.split_top(self.px(40.0), gap);
        self.transport_row(&v, transport);
        let (loops, rest) = rest.split_top(self.px(28.0), gap);
        self.loop_row(&v, loops);
        let (tabs, pads) = rest.split_top(self.px(18.0), self.px(4.0));
        self.pad_tabs(&v, tabs);
        self.pads(&v, pads);
    }

    /// The four-deck layout's deck: the header and overview, one row of transport
    /// and loop buttons, then the pad tabs and pads, with the tempo fader on the outer
    /// edge. The overview gives way first when the panel is short.
    pub fn deck_compact(&mut self, v: DeckView<'_>) {
        self.panel(v.area);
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
        let (transport, rest) = controls.split_top(self.px(28.0), gap);
        self.compact_row(&v, transport);
        let (tabs, pads) = rest.split_top(self.px(14.0), self.px(3.0));
        self.pad_tabs(&v, tabs);
        if pads.height >= self.px(12.0) {
            self.pads(&v, pads);
        }
    }

    /// CUE, PLAY, SYNC and KEY, then the auto loop and its size, and SLIP if it fits.
    fn compact_row(&mut self, v: &DeckView<'_>, area: Area) {
        let d = v.d;
        let deck = v.deck;
        let color = th().decks[deck.index()];
        let gap = self.px(5.0);
        let playing = d.transport.is_moving();
        let cue_lit = d.track.is_some()
            && (d.transport == Transport::CuePreview || (!playing && d.position == d.cue));
        let (cue, rest) = area.split_left(self.px(44.0), gap);
        self.button(cue, "CUE", cue_lit, th().cue, UiAction::Cue(deck));
        let (play, rest) = rest.split_left(self.px(44.0), gap);
        let icon = match playing {
            true => Icon::Pause,
            false => Icon::Play,
        };
        self.icon_button(
            play,
            icon,
            playing,
            th().play,
            UiAction::Deck(deck, DeckAction::PlayPause),
        );
        let sync_label = match d.sync_master && d.sync_lock {
            true => "MASTER",
            false => "SYNC",
        };
        let (sync, rest) = rest.split_left(self.px(54.0), gap);
        self.button(sync, sync_label, d.sync_lock, color, UiAction::Sync(deck));
        let (key, rest) = rest.split_left(self.px(40.0), gap * 2.0);
        self.button(
            key,
            "KEY",
            d.key_lock,
            th().key_lock,
            UiAction::Deck(deck, DeckAction::ToggleKeyLock),
        );

        let step = self.px(24.0);
        let loop_w = self.px(64.0);
        if rest.width < step * 2.0 + loop_w + gap * 2.0 {
            return;
        }
        let (halve, rest) = rest.split_left(step, gap);
        let (size, rest) = rest.split_left(loop_w, gap);
        let (double, rest) = rest.split_left(step, gap * 2.0);
        self.icon_button(
            halve,
            Icon::Left,
            false,
            th().text,
            UiAction::LoopSize(deck, 0.5),
        );
        self.icon_button(
            double,
            Icon::Right,
            false,
            th().text,
            UiAction::LoopSize(deck, 2.0),
        );
        let beats = match d.loop_active {
            true => d
                .loop_region
                .zip(d.grid)
                .map(|(r, g)| (r.len() / g.period) as f32)
                .unwrap_or(v.loop_beats),
            false => v.loop_beats,
        };
        let label = format!("LOOP  {}", beats_label(beats));
        self.button(
            size,
            &label,
            d.loop_active,
            th().loops,
            UiAction::AutoLoop(deck),
        );
        let slip_w = self.px(42.0);
        if rest.width >= slip_w * 2.0 + gap {
            let (slip, rest) = rest.split_left(slip_w, gap);
            self.button(
                slip,
                "SLIP",
                d.slip_mode,
                th().filter,
                UiAction::Deck(deck, DeckAction::ToggleSlipMode),
            );
            let (reverse, _) = rest.split_left(slip_w, gap);
            self.button(
                reverse,
                "REV",
                d.reverse,
                th().warning,
                UiAction::Deck(deck, DeckAction::ToggleReverse),
            );
        }
    }

    /// Browse mode's slim deck: the header and the overview, no controls.
    pub fn deck_strip(&mut self, v: DeckView<'_>) {
        self.panel(v.area);
        let gap = self.px(6.0);
        let inner = v.area.inset(self.px(8.0));
        let (header, rest) = inner.split_top(self.px(40.0), gap);
        self.deck_header(&v, header);
        self.overview(v.deck, rest, v.d, v.analysis, v.phrases, v.style);
        self.stems_progress(&v, rest);
    }

    fn deck_header(&mut self, v: &DeckView<'_>, area: Area) {
        let color = th().decks[v.deck.index()];
        let d = v.d;
        // Deck letter: filled when this deck takes the keyboard.
        let (tile, rest) = area.split_left(area.height, self.px(10.0));
        let r = self.px(5.0);
        let letter_color = match v.selected {
            true => {
                self.push(
                    Rect::new(tile.x, tile.y, tile.width, tile.height, color)
                        .gradient(darker(color, 0.7))
                        .rounded(r),
                );
                ink_on(color)
            }
            false => {
                self.push(
                    Rect::new(tile.x, tile.y, tile.width, tile.height, color)
                        .rounded(r)
                        .stroke(self.px(1.5)),
                );
                color
            }
        };
        self.bold(tile, deck_letter(v.deck), 20.0, letter_color, Align::Center);
        self.hit(tile, Control::Button(UiAction::Select(v.deck)));

        // Right: key, BPM and time, each a big figure over a small one.
        let (time, rest) = rest.split_right(self.px(82.0), self.px(10.0));
        let (bpm, rest) = rest.split_right(self.px(76.0), self.px(10.0));
        let (key, title) = rest.split_right(self.px(46.0), self.px(10.0));
        let (big, small) = (18.0, 9.5);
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
        let bpm_text = match (
            d.bpm(v.sample_rate),
            v.analysis.and_then(TrackAnalysis::kick_bpm),
        ) {
            (Some(bpm), _) => format!("{bpm:.2}"),
            // No trusted grid: a rough figure from the kicks.
            (None, Some(bpm)) => format!("~{:.1}", bpm * d.tempo_rate as f64),
            (None, None) => "—".to_string(),
        };
        let bpm_color = match d.sync_master {
            true => color,
            false => th().text,
        };
        if d.track.is_some() {
            self.bold(top, bpm_text, big, bpm_color, Align::Right);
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

        // Key chip in the key's colour; outlined in green when it mixes with the other
        // deck.
        if let Some(k) = v.key {
            let chip_h = self.px(20.0);
            let chip = Area::new(key.x, key.y + self.px(2.0), key.width, chip_h);
            let fill = key_color(k.key);
            self.rounded(chip, self.px(4.0), fill);
            if k.compatible {
                self.push(
                    Rect::new(
                        chip.x - self.px(2.0),
                        chip.y - self.px(2.0),
                        chip.width + self.px(4.0),
                        chip.height + self.px(4.0),
                        th().play,
                    )
                    .rounded(self.px(5.0))
                    .stroke(self.px(1.5)),
                );
            }
            self.bold(
                chip,
                k.key.name(v.notation),
                11.0,
                ink_on(fill),
                Align::Center,
            );
            let below = Area::new(
                key.x,
                chip.bottom() + self.px(2.0),
                key.width,
                key.bottom() - chip.bottom() - self.px(2.0),
            );
            let note = match (k.shift, d.key_lock) {
                (_, true) => "LOCK".to_string(),
                (0, false) => String::new(),
                (shift, false) => format!("{shift:+}"),
            };
            self.label(below, note, 8.5, th().soft_text, Align::Center);
        }

        // Title over artist.
        let (top, bottom) = title.split_top(title.height * 0.55, 0.0);
        match (d.track, v.info) {
            (None, _) => self.label(top, "No track", 14.0, th().dim_text, Align::Left),
            (Some(_), None) => self.label(top, "Loading…", 14.0, th().soft_text, Align::Left),
            (Some(_), Some(info)) => {
                self.bold(top, info.title.clone(), 14.0, th().text, Align::Left);
                if let Some(artist) = &info.artist {
                    self.label(bottom, artist.clone(), 11.0, th().soft_text, Align::Left);
                }
            }
        }
    }

    /// th().cue, th().play, SYNC, KEY LOCK; then nudge and fine tempo steps.
    fn transport_row(&mut self, v: &DeckView<'_>, area: Area) {
        let d = v.d;
        let deck = v.deck;
        let color = th().decks[deck.index()];
        let gap = self.px(6.0);
        let playing = d.transport.is_moving();
        let cue_lit = d.track.is_some()
            && (d.transport == Transport::CuePreview || (!playing && d.position == d.cue));
        // A narrow panel (a 1024-wide screen) has smaller buttons, and leaves out the
        // fine tempo ones: the fader does that.
        let narrow = area.width < self.px(NARROW);
        let (big, sync_w, key_w, small, right_w) = match narrow {
            true => (46.0, 58.0, 40.0, 24.0, 2.0 * 24.0 + 6.0),
            false => (60.0, 64.0, 52.0, 30.0, 4.0 * 30.0 + 2.0 * 6.0 + 10.0),
        };
        let big = self.px(big);
        let (cue, rest) = area.split_left(big, gap);
        self.button(cue, "CUE", cue_lit, th().cue, UiAction::Cue(deck));
        let (play, rest) = rest.split_left(
            big,
            match narrow {
                true => gap,
                false => gap * 2.0,
            },
        );
        let icon = match playing {
            true => Icon::Pause,
            false => Icon::Play,
        };
        self.icon_button(
            play,
            icon,
            playing,
            th().play,
            UiAction::Deck(deck, DeckAction::PlayPause),
        );

        let small = self.px(small);
        let (right, rest) = rest.split_right(self.px(right_w), gap);
        let sync_label = match d.sync_master && d.sync_lock {
            true => "MASTER",
            false => "SYNC",
        };
        let (sync, rest) = rest.split_left(self.px(sync_w), gap);
        self.button(sync, sync_label, d.sync_lock, color, UiAction::Sync(deck));
        let (key, _) = rest.split_left(self.px(key_w), gap);
        self.button(
            key,
            "KEY",
            d.key_lock,
            th().key_lock,
            UiAction::Deck(deck, DeckAction::ToggleKeyLock),
        );

        // Bend (arrows) and fine tempo (−/+), both repeat while held.
        let (bend, tempo) = right.split_left(small * 2.0 + gap, self.px(10.0));
        let mut bends = bend.columns(2, gap);
        if let (Some(slow), Some(fast)) = (bends.next(), bends.next()) {
            self.icon_button(
                slow,
                Icon::Left,
                false,
                th().text,
                UiAction::Nudge(deck, -KEY_NUDGE),
            );
            self.icon_button(
                fast,
                Icon::Right,
                false,
                th().text,
                UiAction::Nudge(deck, KEY_NUDGE),
            );
        }
        if narrow {
            return;
        }
        let mut steps = tempo.columns(2, gap);
        if let (Some(down), Some(up)) = (steps.next(), steps.next()) {
            self.button(
                down,
                "−",
                false,
                th().text,
                UiAction::Tempo(deck, -TEMPO_FINE),
            );
            self.button(up, "+", false, th().text, UiAction::Tempo(deck, TEMPO_FINE));
        }
    }

    /// Loop in/out, the auto-loop size and its halve/double steps, reloop.
    fn loop_row(&mut self, v: &DeckView<'_>, area: Area) {
        let d = v.d;
        let deck = v.deck;
        let gap = self.px(6.0);
        // A narrow panel has smaller buttons and leaves out RELOOP.
        let narrow = area.width < self.px(NARROW);
        let (in_out_w, reverse_w, slip_w, step) = match narrow {
            true => (74.0, 34.0, 38.0, 22.0),
            false => (96.0, 44.0, 44.0, 30.0),
        };
        let (in_out, rest) = area.split_left(self.px(in_out_w), gap);
        let mut cells = in_out.columns(2, gap);
        if let (Some(loop_in), Some(loop_out)) = (cells.next(), cells.next()) {
            self.button(
                loop_in,
                "IN",
                d.loop_in.is_some(),
                th().loops,
                UiAction::Deck(deck, DeckAction::LoopIn),
            );
            self.button(
                loop_out,
                "OUT",
                false,
                th().loops,
                UiAction::Deck(deck, DeckAction::LoopOut),
            );
        }
        // Reverse and slip mode, at the far right.
        let (reverse, rest) = rest.split_right(self.px(reverse_w), gap);
        self.button(
            reverse,
            "REV",
            d.reverse,
            th().warning,
            UiAction::Deck(deck, DeckAction::ToggleReverse),
        );
        let (slip, mut rest) = rest.split_right(self.px(slip_w), gap);
        self.button(
            slip,
            "SLIP",
            d.slip_mode,
            th().filter,
            UiAction::Deck(deck, DeckAction::ToggleSlipMode),
        );
        if !narrow {
            let (reloop, left) = rest.split_right(self.px(64.0), gap);
            self.button(
                reloop,
                "RELOOP",
                false,
                th().loops,
                UiAction::Deck(deck, DeckAction::ReloopExit),
            );
            rest = left;
        }
        let step = self.px(step);
        let (halve, rest) = rest.split_left(step, gap);
        let (double, size) = rest.split_right(step, gap);
        self.icon_button(
            halve,
            Icon::Left,
            false,
            th().text,
            UiAction::LoopSize(deck, 0.5),
        );
        self.icon_button(
            double,
            Icon::Right,
            false,
            th().text,
            UiAction::LoopSize(deck, 2.0),
        );
        let beats = match d.loop_active {
            true => d
                .loop_region
                .zip(d.grid)
                .map(|(r, g)| (r.len() / g.period) as f32)
                .unwrap_or(v.loop_beats),
            false => v.loop_beats,
        };
        let label = format!("LOOP  {}", beats_label(beats));
        self.button(
            size,
            &label,
            d.loop_active,
            th().loops,
            UiAction::AutoLoop(deck),
        );
    }

    fn pad_tabs(&mut self, v: &DeckView<'_>, area: Area) {
        let color = th().decks[v.deck.index()];
        let modes = [
            ("HOT CUE", PadMode::HotCue),
            ("ROLL", PadMode::Roll),
            ("JUMP", PadMode::Jump),
            ("GRID", PadMode::Grid),
            ("STEMS", PadMode::Stems),
            ("SAMPLER", PadMode::Sampler),
        ];
        let mut x = area.x;
        for (label, mode) in modes {
            // As wide as the label, plus a gap.
            let tab_w = self.px(label.len() as f32 * 6.2 + 11.0);
            let tab = Area::new(x, area.y, tab_w, area.height);
            let active = v.pads.mode == mode;
            let ink = match active {
                true => th().text,
                false => th().soft_text,
            };
            self.bold(tab, label, 9.0, ink, Align::Left);
            if active {
                let w = self.px(label.len() as f32 * 6.2);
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
                true => "TAP A CUE",
                false => "DELETE",
            };
            self.tinted_button(
                delete,
                label,
                v.pads.delete_armed,
                th().danger,
                UiAction::DeleteArm(v.deck),
            );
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
            self.label(caption, "LOAD", 7.0, th().dim_text, Align::Center);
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
            true => "WAIT",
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
        let gap = self.px(4.0);
        let needed = self.px(48.0 + 42.0 + 36.0 + 18.0) + gap * 3.0;
        if area.right() - needed < min_x {
            return;
        }
        let (delete, rest) = area.split_right(self.px(48.0), gap);
        let label = match v.pads.delete_armed {
            true => "PAD?",
            false => "DELETE",
        };
        self.tinted_button(
            delete,
            label,
            v.pads.delete_armed,
            th().danger,
            UiAction::DeleteArm(v.deck),
        );
        let (mode, rest) = rest.split_right(self.px(42.0), gap);
        let label = match v.pads.mode_armed {
            true => "PAD?",
            false => "MODE",
        };
        self.tinted_button(
            mode,
            label,
            v.pads.mode_armed,
            th().cue,
            UiAction::SamplerModeArm(v.deck),
        );
        let (sync, rest) = rest.split_right(self.px(36.0), gap);
        self.button(
            sync,
            "SYNC",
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
        let chip = self.px(16.0);
        let gap = self.px(3.0);
        let width = chip * STEM_COUNT as f32 + gap * (STEM_COUNT - 1) as f32;
        if area.right() - width < min_x {
            return;
        }
        let mut x = area.right() - width;
        for stem in Stem::ALL {
            let cell = Area::new(x, area.y + self.px(1.0), chip, area.height - self.px(2.0));
            let playing = !stems.muted[stem.index()];
            let letter = &stem.label()[..1];
            self.tinted_button(
                cell,
                letter,
                playing,
                th().stems[stem.index()],
                UiAction::Deck(v.deck, DeckAction::ToggleStem(stem)),
            );
            x += chip + gap;
        }
    }

    /// Along the bottom of the overview, which parts of the track have stems so far.
    fn stems_progress(&mut self, v: &DeckView<'_>, area: Area) {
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
        let d = v.d;
        let deck = v.deck;
        for (i, pad) in area.columns(8, self.px(5.0)).enumerate() {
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
                    self.tinted_button(pad, number, cue.is_set(), color, UiAction::HotCue(deck, i));
                    if named {
                        // The number small at the top, the name under it.
                        let inner = pad.inset(self.px(4.0));
                        let (top, rest) = inner.split_top(inner.height * 0.4, 0.0);
                        self.bold(top, &label, 9.0, ink_on(color), Align::Left);
                        self.bold(rest, name, 9.5, ink_on(color), Align::Left);
                    }
                }
                PadMode::Roll => {
                    let (label, beats) = ROLL_PADS[i];
                    let on = d.rolling
                        && d.loop_region.is_some_and(|r| {
                            d.grid.is_some_and(|g| {
                                ((r.len() / g.period) as f32 - beats).abs() < 0.001
                            })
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
                            true => ink_on(color),
                            false => th().soft_text,
                        };
                        self.label(caption, "SOLO", 7.5, ink, Align::Center);
                    }
                }
            }
        }
    }

    /// The tempo range (click to cycle) over a vertical tempo fader: up is slower, as
    /// on a CDJ.
    fn tempo_column(&mut self, v: &DeckView<'_>, area: Area) {
        let deck = v.deck;
        let range = match v.d.tempo_range {
            TempoRange::Percent8 => "±8%",
            TempoRange::Percent16 => "±16%",
            TempoRange::Percent50 => "±50%",
        };
        let (button, fader) = area.split_top(self.px(22.0), self.px(6.0));
        self.button(
            button,
            range,
            false,
            th().text,
            UiAction::Deck(deck, DeckAction::CycleTempoRange),
        );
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
const STEM_PAD_LABELS: [&str; STEM_COUNT] = ["VOX", "MEL", "BASS", "DRUM"];

/// Grid pads: label and edit.
pub(super) const GRID_PADS: [(&str, GridEdit); 8] = [
    ("1 HERE", GridEdit::DownbeatHere),
    ("BEAT ›", GridEdit::NextBeat),
    ("½ BEAT", GridEdit::HalfBeat),
    ("‹ 2 ms", GridEdit::Nudge(-2.0)),
    ("2 ms ›", GridEdit::Nudge(2.0)),
    ("BPM ×2", GridEdit::Scale(2.0)),
    ("BPM ÷2", GridEdit::Scale(0.5)),
    ("RESET", GridEdit::Reset),
];

/// `1/4`, `1`, `16`…
pub fn beats_label(beats: f32) -> String {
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
