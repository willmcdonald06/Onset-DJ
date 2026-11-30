// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hot cue editor: right-click a set hot cue pad to name, colour or delete it.

use dj_engine::DeckId;
use dj_ui::{Align, Color, Rect};

use super::Control;
use super::layout::{Area, Layout};
use super::menu_view::keep_on_screen;
use super::painter::{Painter, ink_on};
use super::theme::*;

/// Longest cue name, in characters.
const MAX_NAME: usize = 40;

/// The colours offered, 0xRRGGBB.
pub const CUE_COLORS: [u32; 8] = [
    0xE5484D, 0xF28C28, 0xF2C230, 0x46C46A, 0x2EC4C6, 0x4C8DFF, 0x9A6BFF, 0xF062B0,
];

/// A hot cue being edited.
#[derive(Debug, Clone, PartialEq)]
pub struct CueEditor {
    pub deck: DeckId,
    pub slot: usize,
    /// Where it was opened.
    pub at: (f32, f32),
    /// The name so far.
    pub name: String,
}

impl CueEditor {
    pub fn type_text(&mut self, text: &str) {
        let room = MAX_NAME.saturating_sub(self.name.chars().count());
        self.name
            .extend(text.chars().filter(|c| !c.is_control()).take(room));
    }
}

const WIDTH: f32 = 250.0;
const HEIGHT: f32 = 108.0;

impl Painter {
    /// A hot cue's colour: the one chosen for it, else its slot's.
    pub fn cue_color(&self, deck: DeckId, slot: usize) -> Color {
        match self.cue_labels[deck.index()][slot].color {
            Some(rgb) => rgb_color(rgb),
            None => th().hot_cues[slot],
        }
    }

    pub fn cue_editor(&mut self, layout: &Layout, editor: &CueEditor) {
        self.popup(|p| {
            let (width, height) = (p.px(WIDTH), p.px(HEIGHT));
            let (x, y) = keep_on_screen(editor.at, width, height, layout);
            let area = Area::new(x, y, width, height);
            p.menu_box(area);
            let inner = area.inset(p.px(12.0));
            let (heading, rest) = inner.split_top(p.px(18.0), p.px(6.0));
            let (delete, title) = heading.split_right(p.px(64.0), p.px(8.0));
            p.bold(
                title,
                format!("Hot cue {}", editor.slot + 1),
                10.5,
                th().soft_text,
                Align::Left,
            );
            p.rounded(delete, p.px(4.0), th().button_bottom);
            p.bold(delete, "DELETE", 9.0, th().danger, Align::Center);
            p.hit(delete, Control::CueDelete);

            let (field, rest) = rest.split_top(p.px(28.0), p.px(10.0));
            p.well(field);
            let text = field.inset_x(p.px(10.0));
            match editor.name.is_empty() {
                true => p.label(
                    text,
                    "Name it, then Enter",
                    11.5,
                    th().dim_text,
                    Align::Left,
                ),
                false => p.label(
                    text,
                    format!("{}|", editor.name),
                    11.5,
                    th().text,
                    Align::Left,
                ),
            }

            // The slot's own colour first, then the choices.
            let chosen = p.cue_labels[editor.deck.index()][editor.slot].color;
            let (swatches, _) = rest.split_top(p.px(22.0), 0.0);
            let choices = std::iter::once(None).chain((0..CUE_COLORS.len()).map(Some));
            for (cell, choice) in swatches
                .columns(CUE_COLORS.len() + 1, p.px(4.0))
                .zip(choices)
            {
                let rgb = choice.map(|i| CUE_COLORS[i]);
                let color = match rgb {
                    Some(rgb) => rgb_color(rgb),
                    None => th().hot_cues[editor.slot],
                };
                p.rounded(cell, p.px(4.0), color);
                if choice.is_none() {
                    p.bold(cell, "A", 9.5, ink_on(color), Align::Center);
                }
                if rgb == chosen {
                    p.push(
                        Rect::new(cell.x, cell.y, cell.width, cell.height, th().strong_text)
                            .rounded(p.px(4.0))
                            .stroke(p.px(2.0)),
                    );
                }
                p.hit(cell, Control::CueColor(choice));
            }
        });
    }
}

/// An 0xRRGGBB colour as drawn.
fn rgb_color(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes().map(srgb_to_linear);
    Color::rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_kept_short_and_free_of_control_characters() {
        let mut editor = CueEditor {
            deck: DeckId::A,
            slot: 0,
            at: (0.0, 0.0),
            name: String::new(),
        };
        editor.type_text("Drop\n\u{1b} é");
        assert_eq!(editor.name, "Drop é");
        editor.type_text(&"x".repeat(100));
        assert_eq!(editor.name.chars().count(), MAX_NAME);
        editor.type_text("y");
        assert_eq!(editor.name.chars().count(), MAX_NAME);
    }
}
