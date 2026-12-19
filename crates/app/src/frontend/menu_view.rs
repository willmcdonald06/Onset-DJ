// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The browser's right-click menu: load, add to a playlist or crate, analyse.

use dj_engine::DeckId;
use dj_library::CollectionKind;
use dj_ui::{Align, Rect};

use super::Control;
use super::layout::{Area, Layout};
use super::painter::{Icon, Painter};
use super::theme::*;

/// What a menu line does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Load(DeckId),
    /// Opens the list of playlists (or crates) to add the track to.
    AddTo(CollectionKind),
    /// Into a crate or playlist, by index into the browser's list.
    Into(usize),
    /// Into a new crate or playlist, named straight away.
    NewInto(CollectionKind),
    /// Out of the crate or playlist being viewed.
    Remove,
    Analyse,
    /// Every track in the list being viewed.
    AnalyseList,
    /// Open the track's folder in the file manager.
    ShowFolder,
}

/// An open right-click menu.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenu {
    /// The library id of the track it is for.
    pub track: i64,
    /// Where it was opened (its top left corner, before keeping it on screen).
    pub at: (f32, f32),
    /// The open submenu.
    pub sub: Option<CollectionKind>,
    /// Ids of the crates and playlists the track is in already.
    pub member_of: Vec<i64>,
    /// The line under the pointer.
    pub hover: Option<MenuItem>,
}

/// One line of a menu; a line with no item is a separator.
#[derive(Debug, Clone)]
pub struct Entry {
    pub item: Option<MenuItem>,
    pub label: String,
    /// Greyed text at the right (a count, a hint).
    pub detail: String,
    pub enabled: bool,
    /// A tick: the track is in this one already.
    pub checked: bool,
}

impl Entry {
    pub fn new(item: MenuItem, label: impl Into<String>) -> Self {
        Self {
            item: Some(item),
            label: label.into(),
            detail: String::new(),
            enabled: true,
            checked: false,
        }
    }

    pub fn separator() -> Self {
        Self {
            item: None,
            label: String::new(),
            detail: String::new(),
            enabled: false,
            checked: false,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

pub struct MenuView<'a> {
    pub menu: &'a ContextMenu,
    /// The track's title, as the menu's heading.
    pub title: &'a str,
    pub entries: &'a [Entry],
    /// The open submenu's lines.
    pub sub: &'a [Entry],
}

const WIDTH: f32 = 236.0;
const LINE: f32 = 26.0;
const FINGER_LINE: f32 = 42.0;
const SEPARATOR: f32 = 9.0;
const HEADING: f32 = 28.0;
const PAD: f32 = 5.0;

impl Painter {
    pub fn context_menu(&mut self, layout: &Layout, v: MenuView<'_>) {
        self.popup(|p| {
            let width = p.px(WIDTH);
            let height = p.menu_height(v.entries, layout) + p.px(HEADING);
            let (x, y) = keep_on_screen(v.menu.at, width, height, layout);
            let column = Area::new(x, y, width, height);
            p.menu_box(column);
            let heading = Area::new(
                x + p.px(12.0),
                y + p.px(PAD),
                width - p.px(24.0),
                p.px(22.0),
            );
            p.bold(heading, v.title, 10.5, th().soft_text, Align::Left);
            let mut sub_at = None;
            let line = p.menu_line_height(v.entries, layout);
            let mut line_y = y + p.px(HEADING);
            for entry in v.entries {
                let h = p.menu_line(column, (line_y, line), entry, v.menu.hover);
                if matches!(entry.item, Some(MenuItem::AddTo(kind)) if v.menu.sub == Some(kind)) {
                    sub_at = Some(line_y - p.px(PAD));
                }
                line_y += h;
            }
            let Some(sub_y) = sub_at.filter(|_| !v.sub.is_empty()) else {
                return;
            };
            // The submenu beside the line that opened it: to the right if it fits.
            let sub_h = p.menu_height(v.sub, layout);
            let gap = p.px(2.0);
            let sub_x = match column.right() + gap + width <= layout.width {
                true => column.right() + gap,
                false => (column.x - gap - width).max(0.0),
            };
            let sub_y = sub_y.min(layout.height - sub_h).max(0.0);
            let sub = Area::new(sub_x, sub_y, width, sub_h);
            p.menu_box(sub);
            let line = p.menu_line_height(v.sub, layout);
            let mut line_y = sub_y + p.px(PAD);
            for entry in v.sub {
                line_y += p.menu_line(sub, (line_y, line), entry, v.menu.hover);
            }
        });
    }

    /// The height of a line: less where all of them wouldn't fit.
    fn menu_line_height(&self, entries: &[Entry], layout: &Layout) -> f32 {
        let lines = entries.iter().filter(|e| e.item.is_some()).count();
        let others = self.px((entries.len() - lines) as f32 * SEPARATOR + HEADING + 2.0 * PAD);
        let room = (layout.height - others) / lines.max(1) as f32;
        let least = self.px(LINE);
        self.px(self.finger(LINE, FINGER_LINE)).min(room).max(least)
    }

    fn menu_height(&self, entries: &[Entry], layout: &Layout) -> f32 {
        let line = self.menu_line_height(entries, layout);
        let lines: f32 = entries
            .iter()
            .map(|e| match e.item {
                Some(_) => line,
                None => self.px(SEPARATOR),
            })
            .sum();
        lines + self.px(2.0 * PAD)
    }

    pub fn menu_box(&mut self, area: Area) {
        let shadow = self.px(4.0);
        self.push(
            Rect::new(
                area.x + shadow / 2.0,
                area.y + shadow,
                area.width,
                area.height,
                th().scrim,
            )
            .rounded(self.px(7.0)),
        );
        self.push(
            Rect::new(area.x, area.y, area.width, area.height, th().popup)
                .gradient(th().popup_bottom)
                .rounded(self.px(6.0)),
        );
        self.push(
            Rect::new(area.x, area.y, area.width, area.height, th().line)
                .rounded(self.px(6.0))
                .stroke(self.px(1.0)),
        );
        // Clicks between lines land on the menu, not on what is under it.
        self.hit(area, Control::MenuBackground);
    }

    /// One line at `y`, `h` tall, in `column`; returns its height.
    fn menu_line(
        &mut self,
        column: Area,
        (y, h): (f32, f32),
        entry: &Entry,
        hover: Option<MenuItem>,
    ) -> f32 {
        let Some(item) = entry.item else {
            let h = self.px(SEPARATOR);
            let line = Area::new(
                column.x + self.px(10.0),
                y + h / 2.0,
                column.width - self.px(20.0),
                self.px(1.0),
            );
            self.fill(line, th().line);
            return h;
        };
        let area = Area::new(
            column.x + self.px(PAD),
            y,
            column.width - self.px(2.0 * PAD),
            h,
        );
        let hovered = hover == Some(item) && entry.enabled;
        if hovered {
            self.rounded(area, self.px(4.0), th().selected_row);
        }
        let ink = match (entry.enabled, hovered) {
            (false, _) => th().dim_text,
            (true, true) => th().strong_text,
            (true, false) => th().text,
        };
        let inner = area.inset_x(self.px(8.0));
        let (tick, rest) = inner.split_left(self.px(14.0), self.px(2.0));
        if entry.checked {
            self.icon(tick, Icon::Check, 10.0, th().loops);
        }
        let arrow = matches!(item, MenuItem::AddTo(_));
        let (label, right) = match arrow {
            true => {
                let (icon, label) = rest.split_right(self.px(12.0), self.px(4.0));
                self.icon(icon, Icon::Right, 9.0, ink);
                (label, label)
            }
            false => (rest, rest),
        };
        self.label(
            label,
            &entry.label,
            self.finger(11.5, 14.0),
            ink,
            Align::Left,
        );
        if !entry.detail.is_empty() {
            self.label(right, &entry.detail, 10.0, th().soft_text, Align::Right);
        }
        if entry.enabled {
            self.hit(area, Control::Menu(item));
        }
        h
    }
}

/// Where a menu opened at `at` goes so that all of it is on screen.
pub fn keep_on_screen(at: (f32, f32), width: f32, height: f32, layout: &Layout) -> (f32, f32) {
    let x = at.0.min(layout.width - width).max(0.0);
    let y = match at.1 + height <= layout.height {
        true => at.1,
        // Up from the pointer when there's no room below.
        false => (at.1 - height).max(0.0),
    };
    (x, y)
}
