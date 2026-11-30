// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is shown while a track or files are dragged over the window, and what dropping
//! them does.

use std::path::PathBuf;

use dj_engine::DeckId;
use dj_ui::{Align, Color, Rect};

use super::file_name;
use super::layout::Area;
use super::painter::Painter;
use super::theme::*;
use super::waves::deck_letter;

/// Files dragged over the window from another program.
#[derive(Debug, Clone, PartialEq)]
pub struct FileHover {
    pub paths: Vec<PathBuf>,
    /// The pointer; `None` where the system doesn't say.
    pub at: Option<(f32, f32)>,
}

/// What dropping files does: folders go into the library, and the first track onto a
/// deck.
#[derive(Debug, Clone, PartialEq)]
pub struct FileDrop {
    pub folders: Vec<PathBuf>,
    pub track: Option<PathBuf>,
    /// Tracks left over.
    pub more: usize,
}

impl FileDrop {
    pub fn new(paths: &[PathBuf]) -> Self {
        let (folders, tracks): (Vec<_>, Vec<_>) =
            paths.iter().cloned().partition(|path| path.is_dir());
        Self {
            folders,
            more: tracks.len().saturating_sub(1),
            track: tracks.into_iter().next(),
        }
    }
}

/// A deck something is dragged over.
#[derive(Debug, Clone, Copy)]
pub struct DropDeck {
    pub deck: DeckId,
    /// Its panel and waveform.
    pub zones: [Area; 2],
    /// Playing, so it won't take a track.
    pub busy: bool,
}

impl Painter {
    /// A track called `title` is dragged at `at`, over `deck` if any.
    pub fn track_drag(&mut self, title: &str, at: (f32, f32), deck: Option<DropDeck>) {
        self.popup(|p| {
            let (label, color) = match deck {
                Some(deck) => p.drop_zone(deck, title),
                None => (title.to_string(), th().decks[0]),
            };
            p.ghost(&label, color, (at.0 + p.px(12.0), at.1 + p.px(8.0)));
        });
    }

    /// Files are dragged over the window, with a track over `deck` if any. `decks` are
    /// those on screen, `width` the window's.
    pub fn file_drag(
        &mut self,
        hover: &FileHover,
        deck: Option<DropDeck>,
        decks: &[DropDeck],
        width: f32,
    ) {
        let files = FileDrop::new(&hover.paths);
        self.popup(|p| {
            let (label, color) = match (&files.track, deck) {
                (Some(track), Some(deck)) => p.drop_zone(deck, &file_name(track)),
                (Some(_), None) => {
                    // Where it can go.
                    for other in decks {
                        p.outline(other, 0.04, 0.5);
                    }
                    ("Drop it on a deck to load it".to_string(), th().popup)
                }
                (None, _) => (folder_label(&files.folders), th().decks[0]),
            };
            let at = match (hover.at, deck) {
                // Clear of the icon the desktop draws at the pointer.
                (Some((x, y)), _) => (x + p.px(12.0), y + p.px(36.0)),
                (None, Some(deck)) => (
                    deck.zones[0].centre_x() - p.px(140.0),
                    deck.zones[0].y + p.px(8.0),
                ),
                (None, None) => (width / 2.0 - p.px(140.0), p.px(60.0)),
            };
            let x = at.0.min(width - p.px(GHOST_WIDTH + 4.0)).max(0.0);
            p.ghost(&label, color, (x, at.1));
        });
    }

    /// Outline a deck, in its colour, or red if it's playing. Returns what dropping
    /// `title` there does, and the colour.
    fn drop_zone(&mut self, target: DropDeck, title: &str) -> (String, Color) {
        let color = self.outline(&target, 0.12, 1.0);
        let letter = deck_letter(target.deck);
        let label = match target.busy {
            true => format!("Deck {letter} is playing"),
            false => format!("Load on deck {letter}: {title}"),
        };
        (label, color)
    }

    fn outline(&mut self, target: &DropDeck, fill: f32, line: f32) -> Color {
        let color = match target.busy {
            true => th().danger,
            false => th().decks[target.deck.index()],
        };
        for zone in target.zones {
            self.rounded(zone, self.px(6.0), color.with_alpha(fill));
            self.push(
                Rect::new(
                    zone.x,
                    zone.y,
                    zone.width,
                    zone.height,
                    color.with_alpha(line),
                )
                .rounded(self.px(6.0))
                .stroke(self.px(2.0)),
            );
        }
        color
    }

    /// The label that follows the pointer.
    fn ghost(&mut self, label: &str, color: Color, (x, y): (f32, f32)) {
        let area = Area::new(x, y, self.px(GHOST_WIDTH), self.px(24.0));
        self.rounded(area, self.px(4.0), color.with_alpha(0.92));
        self.label(
            area.inset_x(self.px(8.0)),
            label.to_string(),
            12.0,
            ink_on(color),
            Align::Left,
        );
    }
}

const GHOST_WIDTH: f32 = 280.0;

fn folder_label(folders: &[PathBuf]) -> String {
    match folders {
        [one] => format!("Add to the library: {}", file_name(one)),
        _ => format!("Add {} folders to the library", folders.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_go_to_the_library_and_one_track_to_a_deck() {
        let folder = std::env::temp_dir();
        let track = |name: &str| PathBuf::from(name);
        let drop = FileDrop::new(&[folder.clone(), track("a.mp3"), track("b.mp3")]);
        assert_eq!(drop.folders, [folder]);
        assert_eq!(drop.track, Some(track("a.mp3")));
        assert_eq!(drop.more, 1);
        assert_eq!(FileDrop::new(&[]).track, None);
    }
}
