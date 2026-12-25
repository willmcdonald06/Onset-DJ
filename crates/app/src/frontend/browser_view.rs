// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The browser, always on screen under the decks: sources, crates and playlists on the
//! left; a toolbar and the track list on the right.

use dj_analysis::{Key as MusicalKey, KeyNotation};
use dj_engine::{DECKS, DeckId};
use dj_library::CollectionKind;
use dj_library::MAX_RATING;
use dj_ui::{Align, Color, Rect, Shape};

use super::drop_view::DropDeck;
use super::layout::Area;
use super::painter::{Icon, Painter, Tier};
use super::theme::*;
use super::waves::deck_letter;
use super::{Control, SideView, UiAction, clock, session_name};
use crate::browser::{Browser, Column, Filter, track_key};

/// What the browser view draws.
pub struct BrowserView<'a> {
    pub area: Area,
    pub browser: &'a Browser,
    /// Arrow keys browse (rather than move tempo).
    pub focused: bool,
    /// Where Enter loads.
    pub selected_deck: DeckId,
    /// Library ids of the tracks on each deck.
    pub loaded: [Option<i64>; DECKS],
    /// Keys on the decks on screen, to mark compatible ones.
    pub deck_keys: [Option<MusicalKey>; DECKS],
    /// The decks on screen, for the LOAD buttons.
    pub decks: &'a [DeckId],
    pub notation: KeyNotation,
    /// A track being dragged: its title and the pointer.
    pub drag: Option<(&'a str, (f32, f32))>,
    /// The deck a dragged track is over.
    pub drop_deck: Option<DropDeck>,
    /// A crate or playlist being named, and the text so far.
    pub naming: Option<(i64, &'a str)>,
    pub delete_armed: bool,
    /// Sidebar rows scrolled out at the top.
    pub side_scroll: usize,
    /// A short screen: what can be done without is left out.
    pub phone: bool,
    /// Cover art thumbnails.
    pub artwork: &'a crate::artwork::Artwork,
}

/// What was drawn, for scrolling.
#[derive(Debug, Clone, Copy)]
pub struct Drawn {
    /// Track rows that fit.
    pub rows: usize,
    /// Sidebar rows below its bottom, and their height.
    pub side_hidden: usize,
    pub side_row: f32,
}

impl Painter {
    pub fn browser(&mut self, v: BrowserView<'_>) -> Drawn {
        self.panel(v.area);
        if v.focused {
            let accent = th().decks[v.selected_deck.index()];
            self.push(
                Rect::new(
                    v.area.x,
                    v.area.y,
                    v.area.width,
                    v.area.height,
                    accent.with_alpha(0.55),
                )
                .rounded(self.px(6.0))
                .stroke(self.px(1.0)),
            );
        }
        self.hit(v.area, Control::BrowserArea);
        let inner = v.area.inset(self.px(match v.phone {
            true => 5.0,
            false => 8.0,
        }));
        let toolbar_h = match v.phone {
            true => 36.0,
            false => self.finger(28.0, 44.0),
        };
        let (side, main) = inner.split_left(
            self.px(match v.phone {
                true => 150.0,
                false => 196.0,
            }),
            self.px(10.0),
        );
        let side_hidden = self.sidebar(&v, side);
        let (toolbar, table) = main.split_top(self.px(toolbar_h), self.px(self.finger(6.0, 4.0)));
        self.toolbar(&v, toolbar);
        let rows = self.track_table(&v, table);

        if let Some((title, at)) = v.drag {
            self.track_drag(title, at, v.drop_deck);
        }
        Drawn {
            rows,
            side_hidden,
            side_row: self.px(self.finger(SIDE_ROW.0, SIDE_ROW.1)),
        }
    }

    /// Returns how many of its rows are below its bottom.
    fn sidebar(&mut self, v: &BrowserView<'_>, area: Area) -> usize {
        self.well(area);
        self.hit(area, Control::Sidebar);
        let browser = v.browser;
        let dragging = v.drag.is_some();
        let pointer = v.drag.map_or((-1.0, -1.0), |d| d.1);
        let row_h = self.px(self.finger(SIDE_ROW.0, SIDE_ROW.1));
        let text = self.finger(12.0, 14.0);
        let pad = self.px(10.0);
        let top = area.y + self.px(4.0);
        let bottom = area.bottom() - self.px(4.0);
        let mut y = top - v.side_scroll as f32 * row_h;
        let hidden = |y: f32| y < top - 0.5 || y + row_h > bottom;

        let heading = |painter: &mut Painter, y: f32, label: &str| {
            let head = Area::new(area.x + pad, y, area.width - 2.0 * pad, row_h);
            painter.bold(head, label, 10.5, th().soft_text, Align::Left);
        };
        if !hidden(y) {
            heading(self, y, "Collection");
        }
        y += row_h;
        let mut sources: Vec<(String, bool, Filter, Control)> = vec![(
            "All tracks".to_string(),
            false,
            Filter::All,
            Control::BrowserSource(0),
        )];
        for (i, s) in browser.sources.iter().enumerate() {
            sources.push((
                s.name.clone(),
                s.removable,
                Filter::Folder(s.path.clone()),
                Control::BrowserSource(i + 1),
            ));
        }
        for (name, usb, filter, control) in sources {
            if hidden(y) {
                y += row_h;
                continue;
            }
            let row = Area::new(area.x, y, area.width, row_h);
            let active = browser.filter == filter;
            self.side_row(row, active, false);
            let icon = match (&filter, usb) {
                (Filter::All, _) => Icon::Record,
                (_, true) => Icon::Drive,
                (_, false) => Icon::Folder,
            };
            let text_area = self.side_icon(row, pad, icon, side_icon_ink(active));
            self.label(text_area, name, text, side_ink(active), Align::Left);
            self.hit(row, control);
            y += row_h;
        }

        // While DJing: what fits the track playing, and what has been played.
        let views = [
            (SideView::Matching, Filter::Matching, "Matching".to_string()),
            (SideView::History, Filter::History, "History".to_string()),
        ];
        for (view, filter, name) in views {
            if hidden(y) {
                y += row_h;
                continue;
            }
            let row = Area::new(area.x, y, area.width, row_h);
            let active = browser.filter == filter;
            self.side_row(row, active, false);
            // Matching's icon lights when there is a playing track to match.
            let (icon, ink) = match view {
                SideView::Matching => (
                    Icon::Matching,
                    match browser.matching.is_some() {
                        true => th().loops,
                        false => side_icon_ink(active),
                    },
                ),
                SideView::History | SideView::Session(_) => (Icon::Clock, side_icon_ink(active)),
            };
            let text_area = self.side_icon(row, pad, icon, ink);
            let text_area = match view {
                SideView::History => {
                    let (count, rest) = text_area.split_right(self.px(36.0), self.px(4.0));
                    let n = format!("{}", browser.history.len());
                    self.label(count, n, 10.0, th().soft_text, Align::Right);
                    rest
                }
                _ => text_area,
            };
            self.label(text_area, name, text, side_ink(active), Align::Left);
            self.hit(row, Control::BrowserView(view));
            y += row_h;
        }

        for (title, kind) in [
            ("Crates", CollectionKind::Crate),
            ("Playlists", CollectionKind::Playlist),
        ] {
            y += self.px(6.0);
            if !hidden(y) {
                heading(self, y, title);
                let plus_w = self.px(self.finger(20.0, 44.0));
                let plus = Area::new(
                    area.right() - pad - plus_w,
                    y + self.px(2.0),
                    plus_w,
                    row_h - self.px(4.0),
                );
                let tier = match self.touch {
                    true => Tier::Plain,
                    false => Tier::Quiet,
                };
                self.tiered(tier, |p| {
                    p.button(plus, "+", false, th().text, UiAction::NewCollection(kind));
                });
            }
            y += row_h;
            for (index, collection) in browser.collections.iter().enumerate() {
                if collection.kind != kind {
                    continue;
                }
                if hidden(y) {
                    y += row_h;
                    continue;
                }
                let row = Area::new(area.x, y, area.width, row_h);
                let viewing = browser.filter.collection_id() == Some(collection.id);
                let drop_target = dragging && row.contains(pointer.0, pointer.1);
                self.side_row(row, viewing, drop_target);
                let icon = match kind {
                    CollectionKind::Crate => Icon::Crate,
                    CollectionKind::Playlist => Icon::Playlist,
                };
                let text_area = self.side_icon(row, pad, icon, side_icon_ink(viewing));
                let (count, name_area) = text_area.split_right(self.px(36.0), self.px(4.0));
                match v.naming {
                    Some((id, typed)) if id == collection.id => {
                        self.label(name_area, format!("{typed}|"), text, th().text, Align::Left)
                    }
                    _ => {
                        self.label(
                            name_area,
                            collection.name.clone(),
                            text,
                            side_ink(viewing),
                            Align::Left,
                        );
                        self.label(
                            count,
                            format!("{}", collection.count),
                            10.0,
                            th().soft_text,
                            Align::Right,
                        );
                    }
                }
                self.hit(row, Control::Collection(index));
                y += row_h;
            }
        }

        // Earlier sessions' histories.
        if !browser.sessions.is_empty() {
            y += self.px(6.0);
            if !hidden(y) {
                heading(self, y, "Earlier sets");
            }
            y += row_h;
        }
        for (index, session) in browser.sessions.iter().enumerate() {
            if hidden(y) {
                y += row_h;
                continue;
            }
            let row = Area::new(area.x, y, area.width, row_h);
            let viewing =
                matches!(browser.filter, Filter::Session { start, .. } if start == session.start);
            self.side_row(row, viewing, false);
            let text_area = self.side_icon(row, pad, Icon::Clock, side_icon_ink(viewing));
            let (count, name_area) = text_area.split_right(self.px(36.0), self.px(4.0));
            self.label(
                name_area,
                session_name(session.start),
                text,
                side_ink(viewing),
                Align::Left,
            );
            self.label(
                count,
                format!("{}", session.tracks),
                10.0,
                th().soft_text,
                Align::Right,
            );
            self.hit(row, Control::BrowserView(SideView::Session(index)));
            y += row_h;
        }
        ((y - bottom) / row_h).ceil().max(0.0) as usize
    }

    /// A track's rating: five stars, each one a click target. For fingers only where
    /// `rate`, so that scrolling doesn't.
    fn stars(&mut self, cell: Area, rating: u8, row: usize, rate: bool) {
        let size = self.px(self.finger(11.0, 15.0));
        let step = self.px(self.finger(13.0, 28.0));
        let left = cell.centre_x() - step * MAX_RATING as f32 / 2.0;
        let top = cell.y + (cell.height - size) / 2.0;
        for star in 1..=MAX_RATING {
            let x = left + step * (star - 1) as f32;
            let shape = match star <= rating {
                true => Rect::new(x + (step - size) / 2.0, top, size, size, th().warning)
                    .shape(Shape::Star { outline: 0.0 }),
                false => Rect::new(
                    x + (step - size) / 2.0,
                    top,
                    size,
                    size,
                    th().dim_text.with_alpha(0.6),
                )
                .shape(Shape::Star {
                    outline: self.px(1.0).max(1.0),
                }),
            };
            self.push(shape);
            if rate {
                self.hit(
                    Area::new(x, cell.y, step, cell.height),
                    Control::Rating(row, star),
                );
            }
        }
    }

    /// A sidebar row's background: highlighted when viewed or a drop target.
    fn side_row(&mut self, row: Area, active: bool, drop_target: bool) {
        let r = self.px(3.0);
        let inset = Area::new(
            row.x + self.px(4.0),
            row.y + self.px(1.0),
            row.width - self.px(8.0),
            row.height - self.px(2.0),
        );
        match (drop_target, active) {
            (true, _) => self.rounded(inset, r, mix(th().selected_row, th().text, 0.12)),
            (false, true) => self.rounded(inset, r, th().selected_row),
            (false, false) if self.hovered(row) => self.rounded(inset, r, th().button_top),
            (false, false) => {}
        }
    }

    /// A sidebar row's icon, at its left; returns the rest of the row for its text.
    fn side_icon(&mut self, row: Area, pad: f32, icon: Icon, ink: Color) -> Area {
        let text_area = Area::new(row.x + pad, row.y, row.width - 2.0 * pad, row.height);
        let (cell, rest) = text_area.split_left(self.px(14.0), self.px(8.0));
        let size = self.px(self.finger(10.0, 12.0));
        self.icon(cell, icon, size, ink);
        rest
    }

    fn toolbar(&mut self, v: &BrowserView<'_>, area: Area) {
        let browser = v.browser;
        let gap = self.px(6.0);
        let (search, rest) = area.split_left(
            self.px(self.finger(260.0, 220.0))
                .min(area.width * self.finger(0.35, 0.22)),
            gap * 2.0,
        );
        self.well(search);
        if browser.search_focused {
            self.push(
                Rect::new(
                    search.x,
                    search.y,
                    search.width,
                    search.height,
                    th().decks[0],
                )
                .rounded(self.px(3.0))
                .stroke(self.px(1.0)),
            );
        }
        let (text, color) = match (browser.search.is_empty(), browser.search_focused) {
            (true, false) if self.touch => ("Search".to_string(), th().dim_text),
            (true, false) => ("Search  ( / )".to_string(), th().dim_text),
            (_, true) => (format!("{}|", browser.search), th().text),
            (false, false) => (browser.search.clone(), th().text),
        };
        self.label(
            search.inset_x(self.px(10.0)),
            text,
            self.finger(12.0, 15.0),
            color,
            Align::Left,
        );
        self.hit(search, Control::SearchBox);

        let mut rest = rest;
        let load_w = match v.decks.len() > 2 {
            true => 62.0,
            false => self.finger(74.0, 84.0),
        };
        // The load buttons as one segmented group, each with its deck's colour mark.
        let group_w = self.px(load_w) * v.decks.len() as f32;
        let (group, after) = rest.split_left(group_w, gap);
        let tier = match self.touch {
            true => None,
            false => Some(group),
        };
        let draw = |p: &mut Painter| {
            for (button, &deck) in group.columns(v.decks.len(), 0.0).zip(v.decks) {
                let label = format!("Load {}", deck_letter(deck));
                p.button(
                    button,
                    &label,
                    false,
                    th().decks[deck.index()],
                    UiAction::LoadSelected(deck),
                );
                if button.width >= p.px(70.0) {
                    let mark = Area::new(
                        button.x + p.px(9.0),
                        button.y + (button.height - p.px(6.0)) / 2.0,
                        p.px(6.0),
                        p.px(6.0),
                    );
                    p.rounded(mark, p.px(3.0), th().decks[deck.index()]);
                }
            }
        };
        match tier {
            Some(group) => self.segmented(group, draw),
            None => draw(self),
        }
        rest = after;
        rest = Area::new(rest.x + gap, rest.y, rest.width - gap, rest.height);
        // On a tablet there's only room for these or for a crate's, below.
        let managing = browser.filter.collection_id().is_some() || browser.filter.is_history();
        let scanning = !(self.touch && managing);
        // The rest are text actions (boxes for fingers); a destructive one turns into
        // "Sure?" in the danger colour until pressed again.
        let quiet = match self.touch {
            true => Tier::Plain,
            false => Tier::Quiet,
        };
        let action_w = |p: &Painter, label: &str| match p.touch {
            true => p.px(62.0).max(p.px(9.0 + 7.0 * label.len() as f32)),
            false => p.px(14.0 + 6.2 * label.len() as f32),
        };
        let text_action = |p: &mut Painter, rest: &mut Area, label: &str, armed: bool, action| {
            let (button, after) = rest.split_left(action_w(p, label), gap);
            let color = match armed {
                true => th().danger,
                false => th().soft_text,
            };
            p.tiered(quiet, |p| p.button(button, label, armed, color, action));
            *rest = after;
        };
        if scanning {
            text_action(self, &mut rest, "Rescan", false, UiAction::Rescan);
        }
        if super::touch::PICKS_FOLDERS && scanning {
            text_action(self, &mut rest, "Add folder", false, UiAction::AddFolder);
        }
        // Viewing a crate or playlist: manage it.
        if browser.filter.collection_id().is_some() {
            rest = Area::new(rest.x + gap, rest.y, rest.width - gap, rest.height);
            let delete = match v.delete_armed {
                true => "Sure?",
                false => "Delete",
            };
            let mut actions: Vec<(&str, bool, UiAction)> = vec![
                ("Rename", false, UiAction::RenameCollection),
                (delete, v.delete_armed, UiAction::DeleteCollection),
                ("Remove", false, UiAction::RemoveFromCollection),
            ];
            if browser.filter.is_playlist() {
                actions.push(("Up", false, UiAction::MoveInPlaylist(-1)));
                actions.push(("Down", false, UiAction::MoveInPlaylist(1)));
            }
            for (label, on, action) in actions {
                text_action(self, &mut rest, label, on, action);
            }
        }
        // Viewing a history: keep it as a playlist, or forget an earlier one.
        if browser.filter.is_history() {
            rest = Area::new(rest.x + gap, rest.y, rest.width - gap, rest.height);
            text_action(
                self,
                &mut rest,
                "Save as playlist",
                false,
                UiAction::SaveHistory,
            );
            if let Filter::Session { .. } = browser.filter {
                let label = match v.delete_armed {
                    true => "Sure?",
                    false => "Forget",
                };
                text_action(
                    self,
                    &mut rest,
                    label,
                    v.delete_armed,
                    UiAction::DeleteSession,
                );
            }
        }
        let counts = format!("{} of {} tracks", browser.len(), browser.total());
        let mut status = match browser.status.is_empty() {
            true => counts,
            false => format!("{}  ·  {counts}", browser.status),
        };
        if browser.filter == Filter::Matching {
            rest = Area::new(rest.x + gap, rest.y, rest.width - gap, rest.height);
            let (tolerance, after) = rest.split_left(self.px(62.0), gap);
            let label = format!("±{:.0}%", browser.match_tolerance * 100.0);
            self.tinted_button(
                tolerance,
                &label,
                false,
                th().loops,
                UiAction::MatchTolerance,
            );
            rest = after;
            status = match &browser.matching {
                Some(m) if m.bpm.is_none() && m.key.is_none() => {
                    format!("Waiting for {}'s tempo and key", m.title)
                }
                Some(m) => {
                    let bpm = m
                        .bpm
                        .map(|b| format!("  ·  {b:.1} BPM"))
                        .unwrap_or_default();
                    let key = m
                        .key
                        .map(|k| format!("  ·  {}", k.name(v.notation)))
                        .unwrap_or_default();
                    format!("Fits {}{bpm}{key}  ·  {} tracks", m.title, browser.len())
                }
                None => "Play a track to see what fits it".to_string(),
            };
        }
        let status_area = Area::new(
            rest.x + gap,
            rest.y,
            (rest.width - gap).max(0.0),
            rest.height,
        );
        self.label(status_area, status, 10.0, th().soft_text, Align::Right);
    }

    /// The track list: a row per track with its cover art, title over artist, then
    /// album (where there is room), BPM, key, rating and length. Rows are parted by
    /// hairlines rather than stripes; the selected one is lit.
    fn track_table(&mut self, v: &BrowserView<'_>, area: Area) -> usize {
        let browser = v.browser;
        let row_h = self.px(match v.phone {
            true => 44.0,
            false => self.finger(40.0, 52.0),
        });
        let header_h = self.px(match v.phone {
            true => 22.0,
            false => self.finger(22.0, 30.0),
        });
        let title_size = self.finger(12.5, 15.0);
        let small = self.finger(11.0, 13.0);
        let playlist = browser.filter.is_ordered();
        let badge_w = self.px(24.0);
        let number_w = match playlist {
            true => self.px(30.0),
            false => 0.0,
        };
        let art = row_h - self.px(10.0);
        let art_w = art + self.px(12.0);
        let bpm_w = self.px(60.0);
        let key_w = self.px(56.0);
        let time_w = self.px(56.0);
        let rating_w = match v.phone {
            true => 0.0,
            false => self.px(self.finger(84.0, 150.0)),
        };
        let flexible =
            (area.width - badge_w - number_w - art_w - bpm_w - key_w - rating_w - time_w).max(0.0);
        // The album gets a column once the title has room to breathe.
        let album_w = match flexible > self.px(560.0) {
            true => flexible * 0.42,
            false => 0.0,
        };
        let track_w = flexible - album_w;
        let cell_pad = self.px(8.0);

        // Header: quiet labels over a hairline, aligned with the cells under them.
        let (header, list) = area.split_top(header_h, self.px(2.0));
        self.fill(
            Area::new(
                header.x,
                header.bottom() - self.px(1.0),
                header.width,
                self.px(1.0),
            ),
            th().line,
        );
        let header_ink = |active: bool| match active {
            true => th().text,
            false => th().soft_text,
        };
        let arrow = |column: Column| match (browser.sort == column, browser.ascending) {
            (true, true) => " ▲",
            (true, false) => " ▼",
            (false, _) => "",
        };
        let head_size = self.finger(10.0, 12.0);
        let sortable = |p: &mut Painter, cell: Area, label: &str, column: Column, align: Align| {
            let ink = header_ink(browser.sort == column);
            p.label(
                cell.inset_x(cell_pad / 2.0),
                format!("{label}{}", arrow(column)),
                head_size,
                ink,
                align,
            );
            p.hit(cell, Control::BrowserSort(column));
        };
        let mut x = header.x + badge_w;
        if playlist {
            sortable(
                self,
                Area::new(x, header.y, number_w, header.height),
                "#",
                Column::Position,
                Align::Right,
            );
            x += number_w;
        }
        x += art_w;
        // Title and artist share a column: each its own sort target.
        let half = self.px(72.0).min(track_w / 2.0);
        sortable(
            self,
            Area::new(x - cell_pad / 2.0, header.y, half, header.height),
            "Title",
            Column::Title,
            Align::Left,
        );
        sortable(
            self,
            Area::new(x - cell_pad / 2.0 + half, header.y, half, header.height),
            "Artist",
            Column::Artist,
            Align::Left,
        );
        x += track_w;
        if album_w > 0.0 {
            self.label(
                Area::new(x, header.y, album_w, header.height).inset_x(cell_pad / 2.0),
                "Album",
                head_size,
                th().soft_text,
                Align::Left,
            );
            x += album_w;
        }
        for (label, w, column, align) in [
            ("BPM", bpm_w, Column::Bpm, Align::Right),
            ("Key", key_w, Column::Key, Align::Center),
            ("Rating", rating_w, Column::Rating, Align::Center),
            ("Time", time_w, Column::Length, Align::Right),
        ] {
            if w > 0.0 {
                sortable(
                    self,
                    Area::new(x, header.y, w, header.height),
                    label,
                    column,
                    align,
                );
            }
            x += w;
        }

        let visible = (list.height / row_h).floor().max(1.0) as usize;
        self.hit(list, Control::BrowserList);
        let selected = browser.selected_row();
        for (offset, track) in browser
            .rows()
            .skip(browser.scroll)
            .take(visible)
            .enumerate()
        {
            let row_index = browser.scroll + offset;
            let row = Area::new(list.x, list.y + offset as f32 * row_h, list.width, row_h);
            let is_selected = Some(row_index) == selected;
            let on_deck = v.loaded.contains(&Some(track.id));
            if is_selected {
                self.rounded(row, self.px(4.0), th().selected_row);
                let accent = th().decks[v.selected_deck.index()];
                self.rounded(
                    Area::new(
                        row.x,
                        row.y + self.px(6.0),
                        self.px(2.0),
                        row.height - self.px(12.0),
                    ),
                    self.px(1.0),
                    accent,
                );
            } else if offset + 1 < visible {
                // A hairline under the row, from the art on: the badge column stays clear.
                let from = row.x + badge_w + number_w;
                self.fill(
                    Area::new(
                        from,
                        row.bottom() - self.px(1.0),
                        row.right() - from,
                        self.px(1.0),
                    ),
                    th().line.with_alpha(0.6),
                );
            }
            // Before the cells, so the stars' own targets win.
            self.hit(row, Control::BrowserRow(row_index));
            let mut x = row.x;
            // Which deck it is on, or a tick when it has been played.
            for deck in DeckId::ALL {
                if v.loaded[deck.index()] == Some(track.id) {
                    let chip_h = self.px(16.0);
                    let chip = Area::new(
                        x + self.px(4.0),
                        row.y + (row.height - chip_h) / 2.0,
                        self.px(16.0),
                        chip_h,
                    );
                    let color = th().decks[deck.index()];
                    let ink = self.chip(chip, color, false);
                    self.bold(chip, deck_letter(deck), 9.0, ink, Align::Center);
                }
            }
            let played = browser.was_played(track.id);
            if played && !on_deck {
                let mark = Area::new(x, row.y, badge_w, row.height);
                self.bold(mark, "✓", 11.0, th().loops.with_alpha(0.8), Align::Center);
            }
            x += badge_w;
            if playlist {
                if let Some(position) = browser.playlist_position(track.id) {
                    let cell = Area::new(x, row.y, number_w, row.height).inset_x(cell_pad / 2.0);
                    self.label(
                        cell,
                        format!("{position}"),
                        small,
                        th().soft_text,
                        Align::Right,
                    );
                }
                x += number_w;
            }
            let thumb = Area::new(x, row.y + (row.height - art) / 2.0, art, art);
            let image = v.artwork.get(&track.path);
            self.art(thumb, image.as_ref(), 3.0);
            x += art_w;

            // Played tracks are dimmed, so the ones still to play stand out.
            let (title_ink, artist_ink) = match (is_selected, played) {
                (true, _) => (th().strong_text, th().text),
                (false, true) => (th().soft_text, th().dim_text),
                (false, false) => (th().text, th().soft_text),
            };
            let cell = |x: f32, w: f32| Area::new(x, row.y, w, row.height).inset_x(cell_pad / 2.0);
            let track_cell =
                Area::new(x - cell_pad / 2.0, row.y, track_w, row.height).inset_x(cell_pad / 2.0);
            match &track.artist {
                Some(artist) if !artist.is_empty() => {
                    let mid = row.y + row.height / 2.0;
                    let line = self.px(title_size * 1.25);
                    let top = Area::new(
                        track_cell.x,
                        mid - line - self.px(0.5),
                        track_cell.width,
                        line,
                    );
                    let bottom =
                        Area::new(track_cell.x, mid + self.px(1.0), track_cell.width, line);
                    self.label(top, track.title.clone(), title_size, title_ink, Align::Left);
                    self.label(bottom, artist.clone(), small, artist_ink, Align::Left);
                }
                _ => self.label(
                    track_cell,
                    track.title.clone(),
                    title_size,
                    title_ink,
                    Align::Left,
                ),
            }
            x += track_w;
            if album_w > 0.0 {
                self.label(
                    cell(x, album_w),
                    track.album.clone().unwrap_or_default(),
                    small,
                    artist_ink,
                    Align::Left,
                );
                x += album_w;
            }
            let bpm = track
                .analysis
                .bpm
                .map(|b| format!("{b:.1}"))
                .unwrap_or_default();
            self.label(cell(x, bpm_w), bpm, small + 0.5, title_ink, Align::Right);
            x += bpm_w;
            if let Some(key) = track_key(track) {
                let compatible = v.deck_keys.iter().flatten().any(|d| key.compatible(d));
                let chip_h = self.px(18.0);
                let chip = Area::new(
                    x + self.px(8.0),
                    row.y + (row.height - chip_h) / 2.0,
                    key_w - self.px(16.0),
                    chip_h,
                );
                // The key in its colour, as text; a dot beside it when it mixes with a
                // deck's key.
                let ink = readable(key_color(key));
                if compatible {
                    let d = self.px(5.0);
                    let dot = Area::new(chip.x, chip.y + (chip.height - d) / 2.0, d, d);
                    self.rounded(dot, d / 2.0, th().play);
                }
                self.bold(chip, key.name(v.notation), small, ink, Align::Center);
            }
            x += key_w;
            if rating_w > 0.0 {
                self.stars(
                    Area::new(x, row.y, rating_w, row.height),
                    track.rating,
                    row_index,
                    !self.touch || is_selected,
                );
            }
            x += rating_w;
            let time = track
                .duration
                .map(|d| clock((d * 10.0) as u64, 10))
                .map(|c| {
                    c.trim_end_matches(|ch: char| ch != '.')
                        .trim_end_matches('.')
                        .to_string()
                })
                .unwrap_or_default();
            self.label(cell(x, time_w), time, small, th().soft_text, Align::Right);
        }
        if browser.total() == 0 {
            let (line, _) = list.split_top(row_h * 2.0, 0.0);
            self.label(
                line.inset_x(cell_pad),
                super::touch::NO_TRACKS,
                12.0,
                th().soft_text,
                Align::Left,
            );
        }
        visible
    }
}

/// Sidebar rows, for the mouse and for fingers.
const SIDE_ROW: (f32, f32) = (22.0, 40.0);

fn side_icon_ink(active: bool) -> Color {
    match active {
        true => th().text,
        false => th().soft_text,
    }
}

fn side_ink(active: bool) -> Color {
    match active {
        true => th().strong_text,
        false => th().text,
    }
}
