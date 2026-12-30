// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings screen: a panel over everything, with a page per subject chosen from a
//! sidebar. Each page lists its settings, changed with ◂ ▸, a switch, or a click on the
//! value. Changes apply and save at once.

use dj_ui::{Align, Rect};

use super::layout::{Area, Layout};
use super::painter::{Icon, Painter};
use super::theme::*;
use super::{Control, UiAction};

/// A page of the settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Audio,
    Decks,
    Display,
    Analysis,
    Controller,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 6] = [
        SettingsTab::Audio,
        SettingsTab::Decks,
        SettingsTab::Display,
        SettingsTab::Analysis,
        SettingsTab::Controller,
        SettingsTab::About,
    ];

    fn title(self) -> &'static str {
        match self {
            SettingsTab::Audio => "Audio",
            SettingsTab::Decks => "Decks",
            SettingsTab::Display => "Display",
            SettingsTab::Analysis => "Library",
            SettingsTab::Controller => "Controller",
            SettingsTab::About => "About",
        }
    }

    fn blurb(self) -> &'static str {
        match self {
            SettingsTab::Audio => "Where the sound goes, and how quickly it gets there",
            SettingsTab::Decks => "How the decks behave when the app starts",
            SettingsTab::Display => "Layout, colours and how keys are written",
            SettingsTab::Analysis => "Your music, and what the app works out about it",
            SettingsTab::Controller => "Your MIDI controller and what its controls do",
            SettingsTab::About => "Who made this, and what you may do with it",
        }
    }

    /// A few lines under the page's settings, if it has room for them.
    fn note(self) -> &'static [&'static str] {
        match self {
            SettingsTab::Controller => &[
                "Supported controllers work as soon as they're plugged in.",
                "MIDI learn teaches it any other control: click a button, knob or fader on",
                "screen, then move the one on the controller you want for it.",
            ],
            SettingsTab::About => &crate::brand::LEGAL,
            _ => &[],
        }
    }

    /// The settings on this page, in order.
    pub fn rows(self) -> impl Iterator<Item = SettingRow> {
        SettingRow::ALL
            .into_iter()
            .filter(move |r| r.tab() == self && r.shown())
    }

    pub fn first_row(self) -> SettingRow {
        self.rows().next().unwrap_or(SettingRow::Device)
    }

    /// The page `by` places away, wrapping round.
    pub fn moved(self, by: i32) -> Self {
        let n = Self::ALL.len() as i32;
        let i = Self::ALL.iter().position(|&t| t == self).unwrap_or(0) as i32;
        Self::ALL[(i + by).rem_euclid(n) as usize]
    }
}

/// One setting on the settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingRow {
    Device,
    Buffer,
    Output,
    TempoRange,
    KeyLock,
    Quantize,
    LoopStartsPlay,
    Crossfader,
    Layout,
    TouchView,
    KeyNotation,
    Waveform,
    Theme,
    AnalyseAuto,
    AnalyseGrid,
    AnalyseKey,
    AnalyseStems,
    StemModel,
    StemQuality,
    StemDevice,
    MusicFolders,
    ImportSerato,
    Midi,
    Bluetooth,
    SwapPads,
    About,
}

impl SettingRow {
    pub const ALL: [SettingRow; 26] = [
        SettingRow::Device,
        SettingRow::Buffer,
        SettingRow::Output,
        SettingRow::TempoRange,
        SettingRow::KeyLock,
        SettingRow::Quantize,
        SettingRow::LoopStartsPlay,
        SettingRow::Crossfader,
        SettingRow::Layout,
        SettingRow::TouchView,
        SettingRow::Theme,
        SettingRow::Waveform,
        SettingRow::KeyNotation,
        SettingRow::MusicFolders,
        SettingRow::ImportSerato,
        SettingRow::AnalyseAuto,
        SettingRow::AnalyseGrid,
        SettingRow::AnalyseKey,
        SettingRow::AnalyseStems,
        SettingRow::StemModel,
        SettingRow::StemQuality,
        SettingRow::StemDevice,
        SettingRow::Midi,
        SettingRow::Bluetooth,
        SettingRow::SwapPads,
        SettingRow::About,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingRow::Device => "Output device",
            SettingRow::Buffer => "Buffer size",
            SettingRow::Output => "Outputs",
            SettingRow::TempoRange => "Tempo range",
            SettingRow::KeyLock => "Key lock",
            SettingRow::Quantize => "Quantize",
            SettingRow::LoopStartsPlay => "Loop starts playback",
            SettingRow::Layout => "Layout",
            SettingRow::TouchView => "Touch layout's view",
            SettingRow::KeyNotation => "Key notation",
            SettingRow::Waveform => "Waveform colours",
            SettingRow::Theme => "Theme",
            SettingRow::AnalyseAuto => "What to analyse",
            SettingRow::AnalyseGrid => "BPM and beatgrid",
            SettingRow::AnalyseKey => "Key",
            SettingRow::AnalyseStems => "Stems",
            SettingRow::StemModel => "Stem model",
            SettingRow::StemQuality => "Stem quality",
            SettingRow::StemDevice => "Stems on the graphics card",
            SettingRow::MusicFolders => "Music folders",
            SettingRow::ImportSerato => "Import from Serato",
            SettingRow::Crossfader => "Crossfader",
            SettingRow::Midi => "MIDI controller",
            SettingRow::Bluetooth => "Bluetooth controller",
            SettingRow::SwapPads => "Swap sampler and stem pads",
            SettingRow::About => crate::brand::NAME,
        }
    }

    /// The page this setting is on.
    pub fn tab(self) -> SettingsTab {
        match self {
            SettingRow::Device | SettingRow::Buffer | SettingRow::Output => SettingsTab::Audio,
            SettingRow::TempoRange
            | SettingRow::KeyLock
            | SettingRow::Quantize
            | SettingRow::LoopStartsPlay
            | SettingRow::Crossfader => SettingsTab::Decks,
            SettingRow::Layout
            | SettingRow::TouchView
            | SettingRow::KeyNotation
            | SettingRow::Waveform
            | SettingRow::Theme => SettingsTab::Display,
            SettingRow::MusicFolders
            | SettingRow::ImportSerato
            | SettingRow::AnalyseAuto
            | SettingRow::AnalyseGrid
            | SettingRow::AnalyseKey
            | SettingRow::AnalyseStems
            | SettingRow::StemModel
            | SettingRow::StemQuality
            | SettingRow::StemDevice => SettingsTab::Analysis,
            SettingRow::Midi | SettingRow::Bluetooth | SettingRow::SwapPads => {
                SettingsTab::Controller
            }
            SettingRow::About => SettingsTab::About,
        }
    }

    /// On or off, drawn as a switch.
    pub fn is_switch(self) -> bool {
        matches!(
            self,
            SettingRow::KeyLock
                | SettingRow::Quantize
                | SettingRow::LoopStartsPlay
                | SettingRow::Crossfader
                | SettingRow::SwapPads
                | SettingRow::AnalyseGrid
                | SettingRow::AnalyseKey
                | SettingRow::AnalyseStems
                | SettingRow::StemDevice
        )
    }

    /// Does something, rather than having a value to change.
    pub fn is_button(self) -> bool {
        matches!(
            self,
            SettingRow::Midi
                | SettingRow::Bluetooth
                | SettingRow::MusicFolders
                | SettingRow::ImportSerato
                | SettingRow::StemModel
        )
    }

    /// Whether this system has it. Bluetooth MIDI is connected in Apple's own list on
    /// iOS and macOS, and by the app itself on Linux.
    pub fn shown(self) -> bool {
        match self {
            SettingRow::Bluetooth => {
                cfg!(any(
                    target_os = "ios",
                    target_os = "macos",
                    target_os = "linux"
                ))
            }
            _ => true,
        }
    }

    /// The row `by` places away on the same page, clamped to it.
    pub fn moved(self, by: i32) -> Self {
        let rows: Vec<_> = self.tab().rows().collect();
        let i = rows.iter().position(|&r| r == self).unwrap_or(0) as i32;
        rows[(i + by).clamp(0, rows.len() as i32 - 1) as usize]
    }
}

/// What the settings screen's controls do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettingsAction {
    Open,
    Close,
    /// Show a page (its first setting chosen).
    Tab(SettingsTab),
    Select(SettingRow),
    /// Choose the previous (-1) or next (+1) value.
    Step(SettingRow, i32),
    /// A click on the panel that hits nothing: keeps it open.
    Nothing,
}

/// One row as shown: the current value and a line of detail under it.
pub struct RowView {
    pub row: SettingRow,
    pub value: String,
    pub detail: String,
    /// Detail drawn as a warning (e.g. the device fell back to another setup).
    pub warn: bool,
    /// A button row has something to do.
    pub ready: bool,
    /// For a switch: whether it is on.
    pub on: bool,
}

pub struct SettingsView<'a> {
    pub rows: &'a [RowView],
    pub selected: SettingRow,
    /// Where the settings are saved.
    pub path: &'a str,
}

const HINTS: &str = "↑↓ choose    ◂ ▸ change    Tab next page    Esc close";

impl Painter {
    pub fn settings(&mut self, layout: &Layout, v: SettingsView<'_>) {
        self.popup(|p| {
            let screen = Area::new(0.0, 0.0, layout.width, layout.height);
            p.fill(screen, th().scrim);
            p.hit(
                screen,
                Control::Button(UiAction::Settings(SettingsAction::Close)),
            );

            let tab = v.selected.tab();
            let row_h = p.px(p.finger(62.0, 78.0));
            let most_rows = SettingsTab::ALL
                .iter()
                .map(|t| t.rows().count())
                .max()
                .unwrap_or(1) as f32;
            // Every page is drawn the same size, so switching pages doesn't jump.
            let w = p.px(820.0).min(layout.width - p.px(32.0));
            let h = (row_h * most_rows + p.px(150.0)).min(layout.height - p.px(16.0));
            let panel = Area::new(
                ((layout.width - w) / 2.0).round(),
                ((layout.height - h) / 2.0).round(),
                w,
                h,
            );
            let radius = p.px(10.0);
            p.push(
                Rect::new(panel.x, panel.y, panel.width, panel.height, th().popup)
                    .gradient(th().popup_bottom)
                    .rounded(radius),
            );
            p.push(
                Rect::new(panel.x, panel.y, panel.width, panel.height, th().line)
                    .rounded(radius)
                    .stroke(p.px(1.0)),
            );
            p.hit(
                panel,
                Control::Button(UiAction::Settings(SettingsAction::Nothing)),
            );

            // The sidebar: the pages.
            let (side, main) = panel.split_left(p.px(190.0).min(w * 0.3), 0.0);
            let side = side.inset(p.px(8.0));
            p.rounded(side, p.px(7.0), th().well);
            let side_inner = side.inset(p.px(10.0));
            let (title, mut tabs) = side_inner.split_top(p.px(34.0), p.px(10.0));
            p.icon(
                Area::new(title.x, title.y, p.px(20.0), title.height),
                Icon::Settings,
                p.px(12.0),
                th().soft_text,
            );
            p.bold(
                Area::new(
                    title.x + p.px(28.0),
                    title.y,
                    title.width - p.px(28.0),
                    title.height,
                ),
                "Settings",
                15.0,
                th().strong_text,
                Align::Left,
            );
            for (i, t) in SettingsTab::ALL.into_iter().enumerate() {
                let (item, rest) = tabs.split_top(p.px(p.finger(36.0, 44.0)), p.px(4.0));
                tabs = rest;
                p.settings_tab(item, t, i + 1, t == tab);
            }
            let saved = Area::new(
                side_inner.x,
                side_inner.bottom() - p.px(16.0),
                side_inner.width,
                p.px(16.0),
            );
            p.label(
                saved,
                match p.touch {
                    true => "",
                    false => "Changes save as you make them",
                },
                9.5,
                th().dim_text,
                Align::Left,
            );

            // The page.
            let page = main.inset(p.px(24.0));
            let page = Area::new(
                page.x - p.px(6.0),
                page.y - p.px(4.0),
                page.width + p.px(6.0),
                page.height + p.px(4.0),
            );
            let (head, rest) = page.split_top(p.px(46.0), p.px(10.0));
            let (heading, blurb) = head.split_top(p.px(24.0), 0.0);
            let (close, heading) = heading.split_right(p.px(64.0), p.px(12.0));
            let close_h = p.px(p.finger(26.0, 44.0));
            let close = Area::new(close.x, close.y, close.width, close_h);
            let close_label = match p.touch {
                true => "Done",
                false => "Esc",
            };
            p.bold(heading, tab.title(), 18.0, th().strong_text, Align::Left);
            p.label(blurb, tab.blurb(), 11.0, th().soft_text, Align::Left);
            let close = Area::new(
                close.right() - p.px(40.0),
                close.y,
                p.px(40.0),
                close.height,
            );
            p.tiered(p.quiet_tier(), |p| {
                p.button(
                    close,
                    close_label,
                    false,
                    th().text,
                    UiAction::Settings(SettingsAction::Close),
                )
            });
            p.fill(
                Area::new(rest.x, rest.y - p.px(5.0), rest.width, p.px(1.0)),
                th().line,
            );

            let (list, footer) = rest.split_top(rest.height - p.px(22.0), p.px(4.0));
            let rows: Vec<&RowView> = v.rows.iter().filter(|r| r.row.tab() == tab).collect();
            // A window too short for the page scrolls it to keep the chosen row in view.
            let chosen = rows.iter().position(|r| r.row == v.selected).unwrap_or(0) as f32;
            let total = row_h * rows.len() as f32;
            let scroll = (row_h * (chosen + 1.0) - list.height)
                .max(0.0)
                .min((total - list.height).max(0.0));
            for (i, row) in rows.iter().enumerate() {
                let y = list.y + row_h * i as f32 - scroll;
                if y < list.y - 0.5 || y + row_h > list.bottom() + 0.5 {
                    continue;
                }
                let area = Area::new(list.x, y, list.width, row_h);
                p.setting_row(area, row, row.row == v.selected);
            }

            let mut y = list.y + total - scroll + p.px(14.0);
            for line in tab.note() {
                let at = Area::new(list.x + p.px(12.0), y, list.width - p.px(24.0), p.px(17.0));
                if at.bottom() > list.bottom() {
                    break;
                }
                let ink = match tab {
                    // Legal notices have to be legible.
                    SettingsTab::About => th().text,
                    _ => th().dim_text,
                };
                p.label(at, *line, 10.5, ink, Align::Left);
                y += p.px(17.0);
            }

            let (hints, saved) =
                footer.split_right(p.px(260.0).min(footer.width / 2.0), p.px(16.0));
            let keys = match p.touch {
                true => "",
                false => HINTS,
            };
            p.label(hints, keys, 9.5, th().dim_text, Align::Right);
            let path = match p.touch {
                true => String::new(),
                false => format!("Saved to {}", v.path),
            };
            p.label(saved, path, 9.5, th().dim_text, Align::Left);
        });
    }

    fn settings_tab(&mut self, area: Area, tab: SettingsTab, number: usize, active: bool) {
        if active {
            self.rounded(area, self.px(5.0), th().selected_row);
            let bar = Area::new(
                area.x,
                area.y + self.px(9.0),
                self.px(3.0),
                area.height - self.px(18.0),
            );
            self.rounded(bar, self.px(1.5), th().cue);
        }
        let inner = area.inset_x(self.px(14.0));
        let (num, name) = inner.split_right(self.px(16.0), self.px(4.0));
        match active {
            true => self.bold(name, tab.title(), 12.5, th().strong_text, Align::Left),
            false => self.label(name, tab.title(), 12.5, th().soft_text, Align::Left),
        }
        self.label(num, number.to_string(), 9.5, th().dim_text, Align::Right);
        self.hit(
            area,
            Control::Button(UiAction::Settings(SettingsAction::Tab(tab))),
        );
    }

    fn setting_row(&mut self, area: Area, row: &RowView, selected: bool) {
        let id = row.row;
        let card = Area::new(
            area.x,
            area.y + self.px(3.0),
            area.width,
            area.height - self.px(6.0),
        );
        if selected {
            self.rounded(card, self.px(6.0), th().selected_row.with_alpha(0.6));
        }
        self.hit(
            card,
            Control::Button(UiAction::Settings(SettingsAction::Select(id))),
        );
        let inner = card.inset_x(self.px(12.0));
        let pad = self.px(self.finger(9.0, 4.0));
        let top_h = self.px(self.finger(26.0, 42.0));
        let top = Area::new(inner.x, card.y + pad, inner.width, top_h);
        let detail = Area::new(
            inner.x,
            top.bottom() + self.px(2.0),
            inner.width,
            card.bottom() - top.bottom() - pad,
        );
        let control_w = self.px(250.0).min(inner.width * 0.55);
        let (control, label) = top.split_right(control_w, self.px(12.0));
        let ink = match selected {
            true => th().strong_text,
            false => th().text,
        };
        self.bold(label, id.label(), 12.5, ink, Align::Left);
        let detail_ink = match row.warn {
            true => th().warning,
            false => th().soft_text,
        };
        self.label(detail, &row.detail, 10.5, detail_ink, Align::Left);

        let step = |by| UiAction::Settings(SettingsAction::Step(id, by));
        if id.is_switch() {
            self.switch(control, row.on, step(1));
        } else if id == SettingRow::About || (id == SettingRow::StemModel && !row.ready) {
            self.bold(control, &row.value, 11.0, th().text, Align::Right);
        } else if id.is_button() {
            let (label, color) = match id {
                SettingRow::Midi => ("MIDI learn", th().warning),
                SettingRow::Bluetooth => ("Connect", th().text),
                SettingRow::ImportSerato => ("Import", th().text),
                SettingRow::StemModel => ("Download", th().text),
                _ => ("Remove last", th().text),
            };
            let (learn, value) = control.split_right(self.px(96.0), self.px(6.0));
            self.well(value);
            self.bold(
                value.inset_x(self.px(10.0)),
                &row.value,
                11.0,
                th().text,
                Align::Left,
            );
            self.tiered(self.quiet_tier(), |p| {
                p.button(learn, label, false, color, step(1))
            });
        } else if self.touch {
            let arrow = self.px(48.0);
            let (prev, rest) = control.split_left(arrow, self.px(4.0));
            let (next, value) = rest.split_right(arrow, self.px(4.0));
            self.icon_button(prev, Icon::Left, false, th().text, step(-1));
            self.well(value);
            self.bold(
                value.inset_x(self.px(10.0)),
                &row.value,
                11.0,
                th().text,
                Align::Center,
            );
            self.hit(value, Control::Button(step(1)));
            self.icon_button(next, Icon::Right, false, th().text, step(1));
        } else {
            // One group: ◂ value ▸, the value a segment that steps forward.
            let group = Area::new(
                control.x,
                control.y + (control.height - self.px(26.0)) / 2.0,
                control.width,
                self.px(26.0),
            );
            self.segmented(group, |p| {
                let arrow = p.px(28.0);
                let (prev, rest) = group.split_left(arrow, 0.0);
                let (next, value) = rest.split_right(arrow, 0.0);
                p.icon_button(prev, Icon::Left, false, th().text, step(-1));
                p.button(value, &row.value, false, th().text, step(1));
                p.icon_button(next, Icon::Right, false, th().text, step(1));
            });
        }
    }

    /// An on/off switch at the right of `area`, with its state written beside it.
    fn switch(&mut self, area: Area, on: bool, action: UiAction) {
        let h = self.px(22.0);
        let w = self.px(42.0);
        let track = Area::new(area.right() - w, area.y + (area.height - h) / 2.0, w, h);
        let accent = th().play;
        match on {
            true => self.rounded(track, h / 2.0, accent),
            false => {
                self.rounded(track, h / 2.0, th().well);
                self.push(
                    Rect::new(track.x, track.y, track.width, track.height, th().line)
                        .rounded(h / 2.0)
                        .stroke(self.px(1.0)),
                );
            }
        }
        let knob = h - self.px(6.0);
        let kx = match on {
            true => track.right() - self.px(3.0) - knob,
            false => track.x + self.px(3.0),
        };
        let knob_ink = match on {
            true => ink_on(accent),
            false => th().soft_text,
        };
        self.rounded(
            Area::new(kx, track.y + self.px(3.0), knob, knob),
            knob / 2.0,
            knob_ink,
        );
        let state = Area::new(
            area.x,
            area.y,
            track.x - area.x - self.px(10.0),
            area.height,
        );
        let (text, ink) = match on {
            true => ("On", th().text),
            false => ("Off", th().soft_text),
        };
        self.label(state, text, 11.0, ink, Align::Right);
        self.hit(
            Area::new(
                state.right() - self.px(30.0),
                area.y,
                area.right() - state.right() + self.px(30.0),
                area.height,
            ),
            Control::Button(action),
        );
    }
}

/// The MIDI learn bar's buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LearnAction {
    Done,
    /// Forget every learned control.
    Clear,
}

/// What the MIDI learn bar shows.
pub struct LearnBar<'a> {
    /// The connected controller's name.
    pub controller: Option<&'a str>,
    /// The control picked on screen, waiting for the controller, and where it is.
    pub waiting: Option<(&'a str, Area)>,
    /// The last thing that happened (learned, refused…).
    pub status: &'a str,
}

impl Painter {
    /// MIDI learn: a bar along the bottom (over the browser, never the waveforms) and an
    /// outline round the control being learned.
    pub fn learn_bar(&mut self, layout: &Layout, v: LearnBar<'_>) {
        self.popup(|p| {
            if let Some((_, area)) = v.waiting {
                p.push(
                    Rect::new(
                        area.x - p.px(3.0),
                        area.y - p.px(3.0),
                        area.width + p.px(6.0),
                        area.height + p.px(6.0),
                        th().warning,
                    )
                    .rounded(p.px(5.0))
                    .stroke(p.px(2.0)),
                );
            }
            let h = p.px(56.0);
            // The touch layout's transport and crossfader are at the bottom.
            let y = match p.touch {
                true => layout.top_bar.bottom(),
                false => layout.height - h,
            };
            let bar = Area::new(0.0, y, layout.width, h);
            p.push(
                Rect::new(bar.x, bar.y, bar.width, bar.height, th().learn_bar)
                    .gradient(th().learn_bar_bottom),
            );
            p.fill(Area::new(bar.x, bar.y, bar.width, p.px(2.0)), th().warning);
            p.hit(bar, Control::Button(UiAction::Settings(SettingsAction::Nothing)));
            let inner = Area::new(
                bar.x + p.px(16.0),
                bar.y + p.px(10.0),
                bar.width - p.px(32.0),
                bar.height - p.px(18.0),
            );
            let (done, rest) = inner.split_right(p.px(72.0), p.px(8.0));
            p.button(done, "Done", true, th().warning, UiAction::Learn(LearnAction::Done));
            let (clear, rest) = rest.split_right(p.px(92.0), p.px(16.0));
            p.tinted_button(
                clear,
                "Clear all",
                false,
                th().danger,
                UiAction::Learn(LearnAction::Clear),
            );
            let (title, rest) = rest.split_left(p.px(104.0), p.px(12.0));
            p.bold(title, "MIDI learn", 13.0, th().warning, Align::Left);
            let (top, bottom) = rest.split_top(rest.height / 2.0, 0.0);
            let headline = match (v.controller, v.waiting) {
                (None, _) => "No MIDI controller found: plug one in (it connects within a \
                              couple of seconds)."
                    .to_string(),
                (Some(name), Some((target, _))) => {
                    format!("Now move or press the control for {target} on {name}")
                }
                (Some(name), None) => {
                    format!("Click a button, knob or fader on screen, then use the one on {name} you want for it")
                }
            };
            p.label(top, headline, 12.0, th().text, Align::Left);
            p.label(bottom, v.status, 10.5, th().soft_text, Align::Left);
        });
    }
}
