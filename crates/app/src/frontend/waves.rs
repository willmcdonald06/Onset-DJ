// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The full-width scrolling waveforms, the phase meter between them and the overview
//! strips.

use std::sync::Arc;

use dj_analysis::TrackAnalysis;
use dj_analysis::phrase::{self, Phrase};
use dj_analysis::transients::{self, Transient};
use dj_engine::{DeckId, DeckSnapshot};
use dj_ui::{Align, Color, Rect, Shape, WaveformStyle, WaveformView};

use super::layout::Area;
use super::look::text;
use super::painter::{Painter, ink_on};
use super::theme::*;
use super::{Control, PHASE_BAR_MS};

/// How the scrolling waveforms are drawn, shared by both decks.
#[derive(Debug, Clone, Copy)]
pub struct WaveLook {
    /// Frames per pixel at 1:1 tempo.
    pub base_fpp: f64,
    pub style: WaveformStyle,
    /// Where bar lines run on to: the middle of the transient strip (a height, or
    /// across when the waveforms are vertical).
    pub grid_to: f32,
}

/// Played audio is drawn at this brightness, so what's coming stands out.
const PLAYED_BRIGHTNESS: f32 = 0.55;

impl Painter {
    /// One deck's scrolling waveform, centred on the playhead. `base_fpp` is frames per
    /// pixel at 1:1 tempo; it is scaled by the deck's tempo so both decks scroll at the
    /// same real-time rate and matched beats line up. Bar lines run on to `grid_to`
    /// (the middle of the transient strip), joining the deck's spikes.
    pub fn scrolling(
        &mut self,
        deck: DeckId,
        area: Area,
        d: &DeckSnapshot,
        analysis: Option<&TrackAnalysis>,
        phrases: &[Phrase],
        look: &WaveLook,
    ) {
        let WaveLook {
            base_fpp,
            style,
            grid_to,
        } = *look;
        self.fill(area, th().lane);
        self.fill(
            Area::new(area.x, area.y + area.height / 2.0, area.width, self.px(1.0)),
            th().line,
        );
        // Deck letter at the left edge.
        let color = th().decks[deck.index()];
        let tab = Area::new(area.x, area.y, self.px(2.0), area.height);
        self.overlay_fill(tab, color);
        let chip = Area::new(
            area.x + self.px(2.0),
            area.y + self.px(6.0),
            0.0,
            self.px(16.0),
        );

        let Some(analysis) = analysis else {
            let message = match d.track {
                Some(_) => "Analysing…",
                // The deck says how, and there's nothing to drop.
                None if self.touch => "Empty",
                None => "Empty: load a track from the browser, or drop a file here",
            };
            // Beside the deck letter, clear of the centre line and the playhead.
            let x = chip.right() + self.px(8.0);
            let beside = Area::new(x, chip.y, area.centre_x() - x, chip.height);
            self.label(beside, message, 11.0, th().dim_text, Align::Left);
            return;
        };
        let (start, fpp) = view_window(d, area.width, base_fpp);
        let end = start + area.width as f64 * fpp;
        // Played audio (left of the playhead) dimmed.
        let half = (area.width / 2.0).round();
        for (x, width, brightness) in [
            (area.x, half, PLAYED_BRIGHTNESS),
            (area.x + half, area.width - half, 1.0),
        ] {
            self.scene.waveforms.push(WaveformView {
                data: Arc::clone(&analysis.waveform),
                x,
                y: area.y,
                width,
                height: area.height,
                start_frame: start + (x - area.x) as f64 * fpp,
                frames_per_pixel: fpp,
                brightness,
                style,
                tint: color,
                vertical: false,
            });
        }
        self.hit(area, Control::Waveform(deck, fpp));
        self.phrase_marks(area, phrases, start, fpp, false);
        self.phrase_counter(
            Area::new(
                chip.right() + self.px(6.0),
                chip.y,
                self.px(220.0),
                chip.height,
            ),
            d,
            phrases,
        );

        let x_of = |frame: f64| area.x + ((frame - start) / fpp) as f32;
        // Beatgrid, Serato style: short grey ticks on every beat at the top and bottom
        // edges, a white line with the bar number every four beats (the grid's anchor
        // is a downbeat). Without a grid trusted enough to sync, the analysis's own
        // estimate is shown, so there is always something to line up by eye.
        if let Some(grid) = d.grid.or(analysis.grid.map(|g| g.grid)) {
            let first = grid.beat_at(start.max(0.0)).ceil() as i64;
            let last = grid.beat_at(end).floor() as i64;
            let tick = (area.height * 0.12).max(self.px(5.0));
            for beat in first..=last {
                let x = x_of(grid.frame_of(beat as f64));
                match beat.rem_euclid(4) == 0 {
                    true => {
                        let w = self.px(1.0);
                        let (top, bottom) = (area.y.min(grid_to), area.bottom().max(grid_to));
                        self.overlay(Rect::new(x - w / 2.0, top, w, bottom - top, th().bar_line));
                        if beat >= 0 {
                            let label = Area::new(
                                x + self.px(3.0),
                                area.y + self.px(1.0),
                                self.px(40.0),
                                self.px(13.0),
                            );
                            self.label(
                                label,
                                format!("{}", beat / 4 + 1),
                                9.5,
                                th().bar_number,
                                Align::Left,
                            );
                        }
                    }
                    false => {
                        let w = self.px(1.0);
                        for y in [area.y, area.bottom() - tick] {
                            self.overlay(Rect::new(x - w / 2.0, y, w, tick, th().beat_tick));
                        }
                    }
                }
            }
        }
        // Loop region and the pending loop-in point.
        if let Some(region) = d.loop_region {
            let (x0, x1) = (x_of(region.start.max(start)), x_of(region.end.min(end)));
            if x1 > x0 {
                let alpha = match d.loop_active {
                    true => 0.2,
                    false => 0.07,
                };
                self.overlay(Rect::new(
                    x0,
                    area.y,
                    x1 - x0,
                    area.height,
                    th().loops.with_alpha(alpha),
                ));
                for edge in [region.start, region.end] {
                    if (start..end).contains(&edge) {
                        self.overlay(Rect::new(
                            x_of(edge) - self.px(1.0),
                            area.y,
                            self.px(2.0),
                            area.height,
                            th().loops,
                        ));
                    }
                }
            }
        }
        if let Some(loop_in) = d.loop_in.filter(|at| (start..end).contains(at)) {
            self.overlay(Rect::new(
                x_of(loop_in) - self.px(1.0),
                area.y,
                self.px(2.0),
                area.height,
                th().loops,
            ));
        }
        // Hot cues: a line with a numbered flag at the top.
        for (slot, cue) in d.hot_cues.iter().enumerate() {
            let Some(at) = cue.position().filter(|at| (start..end).contains(at)) else {
                continue;
            };
            let x = x_of(at);
            let color = self.cue_color(deck, slot);
            self.overlay(Rect::new(
                x - self.px(1.0),
                area.y,
                self.px(2.0),
                area.height,
                color,
            ));
            let flag = Area::new(x, area.y, self.px(16.0), self.px(15.0));
            self.overlay(
                Rect::new(flag.x, flag.y, flag.width, flag.height, color).rounded(self.px(2.0)),
            );
            self.bold(
                flag,
                format!("{}", slot + 1),
                10.0,
                ink_on(color),
                Align::Center,
            );
        }
        // While rolling or slipping: where the track really is.
        if let Some(slip) = d.slip_position.filter(|at| (start..end).contains(at)) {
            self.overlay(Rect::new(
                x_of(slip) - self.px(1.0),
                area.y,
                self.px(2.0),
                area.height,
                th().slip_marker,
            ));
        }
        // The cue point: triangles on the edges.
        let cue = d.cue as f64;
        if (start..end).contains(&cue) {
            self.edge_markers(area, x_of(cue), self.px(10.0), th().cue);
        }
    }

    /// Phrases on a scrolling waveform: a strip in each phrase's colour along the
    /// bottom edge (the left edge when vertical), a line where each starts and a tag
    /// with its name.
    fn phrase_marks(
        &mut self,
        area: Area,
        phrases: &[Phrase],
        start: f64,
        fpp: f64,
        vertical: bool,
    ) {
        let length = match vertical {
            true => area.height,
            false => area.width,
        };
        let end = start + length as f64 * fpp;
        let first = phrases.partition_point(|p| p.end <= start);
        let strip = self.px(2.0);
        let gap = self.px(1.0);
        for p in phrases[first..].iter().take_while(|p| p.start < end) {
            let color = th().phrase(p.section).with_alpha(0.8);
            // Along the track, in pixels from the start of the view.
            let (a, b) = (
                (((p.start - start) / fpp) as f32).max(0.0),
                (((p.end - start) / fpp) as f32).min(length),
            );
            let rect = match vertical {
                true => Rect::new(
                    area.x,
                    area.bottom() - b,
                    strip,
                    (b - a - gap).max(0.0),
                    color,
                ),
                false => Rect::new(
                    area.x + a,
                    area.bottom() - strip,
                    (b - a - gap).max(0.0),
                    strip,
                    color,
                ),
            };
            self.overlay(rect);
            if p.start < start {
                continue;
            }
            let at = ((p.start - start) / fpp) as f32;
            let name = p.section.name();
            let tag_w = self.px(5.2) * name.len() as f32 + self.px(8.0);
            let tag_h = self.px(13.0);
            let (line, tag) = match vertical {
                true => {
                    let y = area.bottom() - at;
                    (
                        Rect::new(
                            area.x,
                            y - self.px(0.5),
                            area.width * 0.5,
                            self.px(1.0),
                            color.with_alpha(0.7),
                        ),
                        Area::new(
                            area.x + strip + self.px(2.0),
                            y - tag_h - self.px(1.0),
                            tag_w,
                            tag_h,
                        ),
                    )
                }
                false => {
                    let x = area.x + at;
                    (
                        Rect::new(
                            x - self.px(0.5),
                            area.y + area.height * 0.5,
                            self.px(1.0),
                            area.height * 0.5,
                            color.with_alpha(0.7),
                        ),
                        Area::new(
                            x + self.px(1.0),
                            area.bottom() - strip - tag_h - self.px(1.0),
                            tag_w,
                            tag_h,
                        ),
                    )
                }
            };
            self.overlay(line);
            let ink = phrase_ink(th().phrase(p.section));
            self.lane_label(tag, name, text::CAPTION, ink, Align::Center);
        }
    }

    /// Where the deck is in its phrase: the phrase's name and bar ("Drop 5/16"), then
    /// what comes next.
    fn phrase_counter(&mut self, area: Area, d: &DeckSnapshot, phrases: &[Phrase]) {
        let position = d.position as f64;
        let Some((i, p)) = phrase::at(phrases, position) else {
            return;
        };
        let current = p.bar_at(position);
        let text = format!("{} {current}/{}", p.section.name(), p.bars);
        let w = self.px(5.6) * text.len() as f32 + self.px(10.0);
        // In a narrow (vertical) lane there may be no room for it.
        if w > area.width {
            return;
        }
        let pill = Area::new(area.x, area.y, w, area.height);
        let ink = phrase_ink(th().phrase(p.section));
        self.lane_label(pill, text, 9.5, ink, Align::Center);
        // What comes next (past more of the same), and in how many bars.
        let mut bars_left = p.bars + 1 - current;
        let next = phrases[i + 1..].iter().find(|n| {
            let same = n.section == p.section;
            if same {
                bars_left += n.bars;
            }
            !same
        });
        if let Some(next) = next {
            let rest = Area::new(
                pill.right() + self.px(6.0),
                area.y,
                area.right() - pill.right() - self.px(6.0),
                area.height,
            );
            let text = format!("{} in {bars_left}", next.section.name());
            let w = self.px(5.4) * text.chars().count() as f32 + self.px(10.0);
            if rest.width > w {
                let chip = Area::new(rest.x, rest.y, w, rest.height);
                self.lane_label(chip, text, 9.5, th().soft_text, Align::Center);
            }
        }
    }

    /// The whole track's phrases in a row, `length` frames across: blocks in their
    /// colours, named when `labels` and there is room, the one playing brighter.
    fn phrase_row(
        &mut self,
        area: Area,
        phrases: &[Phrase],
        length: u64,
        position: u64,
        labels: bool,
    ) {
        let length = length.max(1) as f64;
        let x_of = |frame: f64| area.x + area.width * (frame.clamp(0.0, length) / length) as f32;
        let gap = self.px(1.0);
        let playing = phrase::at(phrases, position as f64).map(|(i, _)| i);
        for (i, p) in phrases.iter().enumerate() {
            let (x0, x1) = (x_of(p.start), x_of(p.end));
            let block = Area::new(x0, area.y, (x1 - x0 - gap).max(0.0), area.height);
            // Neutral blocks with the phrase's colour as a line along the top: the
            // colour tells the kind, the block doesn't shout it.
            let color = th().phrase(p.section);
            let (fill, ink) = match Some(i) == playing {
                true => (mix(th().line, color, 0.45), th().strong_text),
                false => (th().line.with_alpha(0.7), th().soft_text),
            };
            self.overlay(
                Rect::new(block.x, block.y, block.width, block.height, fill).rounded(self.px(1.5)),
            );
            let line = self.px(2.0).min(block.height / 3.0);
            self.overlay(Rect::new(block.x, block.y, block.width, line, color));
            let name = p.section.name();
            if labels && block.width >= self.px(4.8) * name.len() as f32 + self.px(4.0) {
                self.bold(block, name, 7.5, ink, Align::Center);
            }
        }
    }

    /// Triangles pointing in from the top and bottom edges of `area` at `x`.
    pub fn edge_markers(&mut self, area: Area, x: f32, size: f32, color: Color) {
        let h = size * 0.7;
        self.overlay(
            Rect::new(x - size / 2.0, area.y, size, h, color)
                .shape(Shape::Triangle { quarter_turns: 1 }),
        );
        self.overlay(
            Rect::new(x - size / 2.0, area.bottom() - h, size, h, color)
                .shape(Shape::Triangle { quarter_turns: 3 }),
        );
    }

    /// The shared centre playhead across both lanes and the phase meter.
    pub fn playhead(&mut self, top: Area, bottom: Area) {
        let w = self.px(2.0);
        let x = top.centre_x() - w / 2.0;
        self.overlay(Rect::new(
            x,
            top.y,
            w,
            bottom.bottom() - top.y,
            th().playhead,
        ));
        let size = self.px(12.0);
        self.edge_markers(
            Area::new(top.x, top.y, top.width, bottom.bottom() - top.y),
            top.centre_x(),
            size,
            th().playhead,
        );
    }

    /// Between the lanes: each deck's transients as spikes coloured like the waveform
    /// there, standing on the centre line: deck A's pointing up, deck B's down, so two
    /// decks in phase have spikes whose bases line up.
    pub fn transients(
        &mut self,
        area: Area,
        decks: [(&DeckSnapshot, &[Transient]); 2],
        base_fpp: f64,
        style: WaveformStyle,
    ) {
        self.fill(area, th().well);
        let mid = area.y + area.height / 2.0;
        self.fill(
            Area::new(area.x, mid - self.px(0.5), area.width, self.px(1.0)),
            th().line,
        );
        let half = area.height / 2.0 - self.px(1.0);
        let w = self.px(3.5);
        for (deck, (d, transients)) in DeckId::PAIR.into_iter().zip(decks) {
            let (start, fpp) = view_window(d, area.width, base_fpp);
            let end = start + area.width as f64 * fpp;
            for t in transients::between(transients, start, end) {
                let x = area.x + ((t.frame as f64 - start) / fpp) as f32;
                let strength = (f32::from(t.bins[3]) / 255.0).powf(0.7);
                let h = half * (0.6 + 0.4 * strength);
                let color = waveform_color(t.bins, style, th().decks[deck.index()]);
                // A spike: a narrow triangle pointing into the strip from its deck's
                // edge, tip towards the middle.
                let faded = darker(color, 0.45);
                // Flat base on the centre line, tip out towards the deck's waveform,
                // so the two decks' bases meet when they are in phase.
                let (y, turns, top, bottom) = match deck.is_left() {
                    true => (mid - h, 3, faded, color),
                    false => (mid, 1, color, faded),
                };
                self.overlay(Rect::new(x - w / 2.0, y, w, h, top).gradient(bottom).shape(
                    Shape::Spike {
                        quarter_turns: turns,
                    },
                ));
            }
        }
    }

    /// How far apart two decks' kicks are: a bar from the centre towards the deck that
    /// is ahead (the first deck's side is left), and the offset in ms.
    pub fn phase_meter(&mut self, area: Area, phase: Option<(f64, DeckId, DeckId)>) {
        let (text, bar_area) = area.split_right(self.px(84.0), self.px(8.0));
        let h = self.px(6.0);
        let y = bar_area.y + (bar_area.height - h) / 2.0;
        let cx = bar_area.centre_x();
        let max = bar_area.width / 2.0;
        self.rounded(
            Area::new(bar_area.x, y, bar_area.width, h),
            h / 2.0,
            th().well,
        );
        self.fill(
            Area::new(
                cx - self.px(0.5),
                y - self.px(2.0),
                self.px(1.0),
                h + self.px(4.0),
            ),
            th().soft_text,
        );
        let Some((offset, first, second)) = phase else {
            self.label(text, "Phase", 9.0, th().dim_text, Align::Left);
            return;
        };
        let fraction = (offset / PHASE_BAR_MS).clamp(-1.0, 1.0) as f32;
        let w = (max * fraction.abs()).max(self.px(2.0));
        let (x, color) = match fraction >= 0.0 {
            true => (cx - w, th().decks[first.index()]),
            false => (cx, th().decks[second.index()]),
        };
        let color = match offset.abs() < 1.0 {
            true => th().play,
            false => color,
        };
        self.rounded(Area::new(x, y, w, h), h / 2.0, color);
        let label = match offset {
            o if o.abs() < 1.0 => "In phase".to_string(),
            o if o > 0.0 => format!("{} +{o:.1} ms", first.letter()),
            o => format!("{} +{:.1} ms", second.letter(), -o),
        };
        self.bold(text, label, 9.5, th().soft_text, Align::Left);
    }

    /// The whole track, with what has played dimmed, cue points and the playhead.
    /// Click or drag to move the playhead.
    pub fn overview(
        &mut self,
        deck: DeckId,
        area: Area,
        d: &DeckSnapshot,
        analysis: Option<&TrackAnalysis>,
        phrases: &[Phrase],
        style: WaveformStyle,
    ) {
        self.well(area);
        if d.track.is_none() || d.length == 0 {
            return;
        }
        let full = area;
        // The phrases under the waveform: a labelled row when there is room, else a
        // thin strip.
        let area = match (phrases.is_empty(), area.height >= self.px(28.0)) {
            (true, _) => area,
            (false, true) => {
                let (wave, row) = area.split_bottom(self.px(11.0), self.px(1.0));
                self.phrase_row(row, phrases, d.length, d.position, true);
                wave
            }
            (false, false) => {
                let (wave, row) = area.split_bottom(self.px(3.0), 0.0);
                self.phrase_row(row, phrases, d.length, d.position, false);
                wave
            }
        };
        let at =
            |frames: u64| area.x + area.width * (frames.min(d.length) as f32 / d.length as f32);
        match analysis {
            Some(analysis) => self.scene.waveforms.push(WaveformView {
                data: Arc::clone(&analysis.waveform),
                x: area.x,
                y: area.y,
                width: area.width,
                height: area.height,
                start_frame: 0.0,
                frames_per_pixel: d.length as f64 / area.width as f64,
                brightness: 0.85,
                style,
                tint: th().decks[deck.index()],
                vertical: false,
            }),
            // Until the analysis lands, show decoding progress.
            None => self.fill(
                Area::new(area.x, area.y, at(d.ready) - area.x, area.height),
                th().line,
            ),
        }
        self.overlay(Rect::new(
            area.x,
            area.y,
            at(d.position) - area.x,
            area.height,
            th().played_shade,
        ));
        if let Some(region) = d.loop_region {
            let (x0, x1) = (at(region.start as u64), at(region.end as u64));
            self.overlay(Rect::new(
                x0,
                area.y,
                (x1 - x0).max(self.px(2.0)),
                area.height,
                th().loops.with_alpha(0.45),
            ));
        }
        for (slot, cue) in d.hot_cues.iter().enumerate() {
            if let Some(frame) = cue.position() {
                let x = at(frame as u64);
                let color = self.cue_color(deck, slot);
                self.overlay(Rect::new(
                    x - self.px(1.0),
                    area.y,
                    self.px(2.0),
                    area.height,
                    color,
                ));
                let flag = Area::new(x - self.px(1.0), area.y, self.px(11.0), self.px(11.0));
                self.overlay(
                    Rect::new(flag.x, flag.y, flag.width, flag.height, color).rounded(self.px(1.5)),
                );
                self.bold(
                    flag,
                    format!("{}", slot + 1),
                    7.5,
                    ink_on(color),
                    Align::Center,
                );
            }
        }
        let cue_size = self.px(9.0);
        self.overlay(
            Rect::new(
                at(d.cue) - cue_size / 2.0,
                area.bottom() - cue_size * 0.7,
                cue_size,
                cue_size * 0.7,
                th().cue,
            )
            .shape(Shape::Triangle { quarter_turns: 3 }),
        );
        self.overlay(Rect::new(
            at(d.position) - self.px(1.0),
            full.y,
            self.px(2.0),
            full.height,
            th().playhead,
        ));
        self.hit(full, Control::Overview(deck, d.length));
    }
}

impl Painter {
    /// One deck's waveform running top to bottom: later audio higher up, scrolling
    /// down past the playhead across the middle. Otherwise as [`Painter::scrolling`].
    pub fn scrolling_vertical(
        &mut self,
        deck: DeckId,
        area: Area,
        d: &DeckSnapshot,
        analysis: Option<&TrackAnalysis>,
        phrases: &[Phrase],
        look: &WaveLook,
    ) {
        let WaveLook {
            base_fpp,
            style,
            grid_to,
        } = *look;
        self.fill(area, th().lane);
        self.fill(
            Area::new(area.centre_x(), area.y, self.px(1.0), area.height),
            th().line,
        );
        let color = th().decks[deck.index()];
        let tab = Area::new(area.x, area.y, area.width, self.px(2.0));
        self.overlay_fill(tab, color);
        let chip = Area::new(area.x, area.y + self.px(8.0), 0.0, self.px(16.0));

        let Some(analysis) = analysis else {
            let message = match d.track {
                Some(_) => "Analysing…",
                None => "Empty",
            };
            self.label(area, message, 11.0, th().dim_text, Align::Center);
            return;
        };
        // `start` is the frame at the bottom edge.
        let (start, fpp) = view_window(d, area.height, base_fpp);
        let end = start + area.height as f64 * fpp;
        // Played audio (below the playhead) dimmed.
        let half = (area.height / 2.0).round();
        for (y, height, from, brightness) in [
            (area.y, area.height - half, half, 1.0),
            (area.y + area.height - half, half, 0.0, PLAYED_BRIGHTNESS),
        ] {
            self.scene.waveforms.push(WaveformView {
                data: Arc::clone(&analysis.waveform),
                x: area.x,
                y,
                width: area.width,
                height,
                start_frame: start + from as f64 * fpp,
                frames_per_pixel: fpp,
                brightness,
                style,
                tint: color,
                vertical: true,
            });
        }
        self.hit(area, Control::Waveform(deck, fpp));
        self.phrase_marks(area, phrases, start, fpp, true);
        self.phrase_counter(
            Area::new(
                chip.right() + self.px(6.0),
                chip.y,
                area.right() - chip.right() - self.px(8.0),
                chip.height,
            ),
            d,
            phrases,
        );

        let y_of = |frame: f64| area.bottom() - ((frame - start) / fpp) as f32;
        let across = |_: &Painter, y: f32, h: f32, color: Color| {
            Rect::new(area.x, y - h / 2.0, area.width, h, color)
        };
        if let Some(grid) = d.grid.or(analysis.grid.map(|g| g.grid)) {
            let first = grid.beat_at(start.max(0.0)).ceil() as i64;
            let last = grid.beat_at(end).floor() as i64;
            let tick = (area.width * 0.12).max(self.px(5.0));
            for beat in first..=last {
                let y = y_of(grid.frame_of(beat as f64));
                match beat.rem_euclid(4) == 0 {
                    true => {
                        let h = self.px(1.0);
                        // On to the middle of the transient strip.
                        let (left, right) = (area.x.min(grid_to), area.right().max(grid_to));
                        self.overlay(Rect::new(left, y - h / 2.0, right - left, h, th().bar_line));
                        // Not over what is above the lane.
                        if beat >= 0 && y - self.px(14.0) >= area.y {
                            let label = Area::new(
                                area.right() - self.px(30.0),
                                y - self.px(14.0),
                                self.px(27.0),
                                self.px(13.0),
                            );
                            self.label(
                                label,
                                format!("{}", beat / 4 + 1),
                                9.5,
                                th().bar_number,
                                Align::Right,
                            );
                        }
                    }
                    false => {
                        let h = self.px(1.0);
                        for x in [area.x, area.right() - tick] {
                            self.overlay(Rect::new(x, y - h / 2.0, tick, h, th().beat_tick));
                        }
                    }
                }
            }
        }
        if let Some(region) = d.loop_region {
            let (y0, y1) = (y_of(region.end.min(end)), y_of(region.start.max(start)));
            if y1 > y0 {
                let alpha = match d.loop_active {
                    true => 0.2,
                    false => 0.07,
                };
                self.overlay(Rect::new(
                    area.x,
                    y0,
                    area.width,
                    y1 - y0,
                    th().loops.with_alpha(alpha),
                ));
                for edge in [region.start, region.end] {
                    if (start..end).contains(&edge) {
                        let rect = across(self, y_of(edge), self.px(2.0), th().loops);
                        self.overlay(rect);
                    }
                }
            }
        }
        if let Some(loop_in) = d.loop_in.filter(|at| (start..end).contains(at)) {
            let rect = across(self, y_of(loop_in), self.px(2.0), th().loops);
            self.overlay(rect);
        }
        for (slot, cue) in d.hot_cues.iter().enumerate() {
            let Some(at) = cue.position().filter(|at| (start..end).contains(at)) else {
                continue;
            };
            let y = y_of(at);
            let color = self.cue_color(deck, slot);
            let rect = across(self, y, self.px(2.0), color);
            self.overlay(rect);
            let flag = Area::new(area.x, y - self.px(15.0), self.px(16.0), self.px(15.0));
            self.overlay(
                Rect::new(flag.x, flag.y, flag.width, flag.height, color).rounded(self.px(2.0)),
            );
            self.bold(
                flag,
                format!("{}", slot + 1),
                10.0,
                ink_on(color),
                Align::Center,
            );
        }
        if let Some(slip) = d.slip_position.filter(|at| (start..end).contains(at)) {
            let rect = across(self, y_of(slip), self.px(2.0), th().slip_marker);
            self.overlay(rect);
        }
        let cue = d.cue as f64;
        if (start..end).contains(&cue) {
            self.side_markers(area, y_of(cue), self.px(10.0), th().cue);
        }
    }

    /// Triangles pointing in from the left and right edges of `area` at `y`.
    pub fn side_markers(&mut self, area: Area, y: f32, size: f32, color: Color) {
        let w = size * 0.7;
        self.overlay(
            Rect::new(area.x, y - size / 2.0, w, size, color)
                .shape(Shape::Triangle { quarter_turns: 0 }),
        );
        self.overlay(
            Rect::new(area.right() - w, y - size / 2.0, w, size, color)
                .shape(Shape::Triangle { quarter_turns: 2 }),
        );
    }

    /// The playhead across both vertical lanes and the strip between them.
    pub fn playhead_vertical(&mut self, left: Area, right: Area) {
        let h = self.px(2.0);
        let y = left.y + left.height / 2.0;
        self.overlay(Rect::new(
            left.x,
            y - h / 2.0,
            right.right() - left.x,
            h,
            th().playhead,
        ));
        let span = Area::new(left.x, left.y, right.right() - left.x, left.height);
        self.side_markers(span, y, self.px(12.0), th().playhead);
    }

    /// The transient strip between vertical lanes: deck A's spikes point left
    /// towards its waveform, deck B's right, from the centre line.
    pub fn transients_vertical(
        &mut self,
        area: Area,
        decks: [(&DeckSnapshot, &[Transient]); 2],
        base_fpp: f64,
        style: WaveformStyle,
    ) {
        self.fill(area, th().well);
        let mid = area.centre_x();
        self.fill(
            Area::new(mid - self.px(0.5), area.y, self.px(1.0), area.height),
            th().line,
        );
        let half = area.width / 2.0 - self.px(1.0);
        let h = self.px(4.5);
        for (deck, (d, transients)) in DeckId::PAIR.into_iter().zip(decks) {
            let (start, fpp) = view_window(d, area.height, base_fpp);
            let end = start + area.height as f64 * fpp;
            for t in transients::between(transients, start, end) {
                let y = area.bottom() - ((t.frame as f64 - start) / fpp) as f32;
                let strength = (f32::from(t.bins[3]) / 255.0).powf(0.7);
                let w = half * (0.6 + 0.4 * strength);
                let color = waveform_color(t.bins, style, th().decks[deck.index()]);
                let (x, turns) = match deck.is_left() {
                    true => (mid - w, 2),
                    false => (mid, 0),
                };
                self.overlay(Rect::new(x, y - h / 2.0, w, h, color).shape(Shape::Spike {
                    quarter_turns: turns,
                }));
            }
        }
    }
}

/// The track frame at the left (or bottom) edge of a scrolling view `width` pixels
/// long, and its
/// frames per pixel: centred on the playhead, scaled by the deck's tempo. Not by a
/// nudge: that should be seen sliding the waveform along (so its beats can be walked
/// onto the other deck's), not stretching it.
fn view_window(d: &DeckSnapshot, width: f32, base_fpp: f64) -> (f64, f64) {
    let speed = d.tempo_rate.max(0.01) as f64;
    let fpp = base_fpp * speed;
    (d.position as f64 - (width as f64 / 2.0) * fpp, fpp)
}

/// The colour the waveform shader gives these bins (see `waveform.wgsl`).
fn waveform_color(bins: [u8; 4], style: WaveformStyle, tint: Color) -> Color {
    let band = |i: usize| (f32::from(bins[i]) / 255.0).powf(0.8);
    let (low, mid, high) = (band(0), band(1), band(2));
    match style {
        // Brighter the more of it is highs, as the core of the waveform is.
        WaveformStyle::Tone => {
            let pale = (high / (low + mid + high + 0.001)).clamp(0.0, 1.0) * 0.6;
            Color::rgb(
                tint.r + (1.0 - tint.r) * pale,
                tint.g + (1.0 - tint.g) * pale,
                tint.b + (1.0 - tint.b) * pale,
            )
        }
        WaveformStyle::Spectrum => {
            let (wl, wm, wh) = (low.powf(2.5), mid.powf(2.5), high.powf(2.5));
            let total = wl + wm + wh + 0.0001;
            let mix = |l: f32, m: f32, h: f32| (wl * l + wm * m + wh * h) / total;
            let (r, g, b) = (
                mix(1.0, 0.25, 0.15),
                mix(0.1, 0.95, 0.45),
                mix(0.03, 0.12, 1.0),
            );
            let peak = r.max(g).max(b).max(0.001);
            Color::rgb(r / peak, g / peak, b / peak)
        }
        WaveformStyle::ThreeBand => match (low >= mid && low >= high, mid >= high) {
            (true, _) => Color::rgb(0.10, 0.32, 0.92),
            (false, true) => Color::rgb(0.98, 0.58, 0.16),
            (false, false) => Color::rgb(0.96, 0.95, 0.92),
        },
    }
}

impl Painter {
    /// Text over a waveform: on a dark backing so it reads over a busy waveform, with
    /// no outline or tint of its own.
    fn lane_label(
        &mut self,
        area: Area,
        content: impl Into<String>,
        size: f32,
        color: Color,
        align: Align,
    ) {
        self.overlay(
            Rect::new(
                area.x,
                area.y,
                area.width,
                area.height,
                th().lane.with_alpha(0.82),
            )
            .rounded(self.px(2.0)),
        );
        self.bold(area, content, size, color, align);
    }
}

/// A phrase's name over a waveform: its colour, lightened so it reads as text.
fn phrase_ink(color: Color) -> Color {
    Color::rgb(
        color.r + (1.0 - color.r) * 0.35,
        color.g + (1.0 - color.g) * 0.35,
        color.b + (1.0 - color.b) * 0.35,
    )
}

pub fn deck_letter(deck: DeckId) -> &'static str {
    deck.letter()
}
