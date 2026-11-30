// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the mouse and each finger are holding.

use std::time::Instant;

use dj_engine::DeckId;
use dj_ui::PointerId;

use super::layout::Area;
use super::{Control, Drag, Slider, UiAction};

/// What a pointer is holding.
#[derive(Debug, Clone, Copy)]
pub enum Grab {
    Button {
        action: UiAction,
        next_repeat: Instant,
    },
    Slider {
        slider: Slider,
        drag: Drag,
        /// Pointer height and the control's value when grabbed (for knobs).
        from_y: f32,
        from_unit: f32,
    },
    Overview {
        deck: DeckId,
        area: Area,
        length: u64,
    },
    /// A browser row pressed; dragging it onto a crate or playlist adds it there.
    Row {
        track: i64,
        from: (f32, f32),
        dragging: bool,
    },
    Waveform {
        deck: DeckId,
        frames_per_pixel: f64,
        /// The pointer along the waveform's time axis (x, or y when vertical).
        last_x: f32,
        vertical: bool,
        /// Dragged (and so scratching) rather than just clicked.
        moved: bool,
    },
}

impl Grab {
    /// Holding this means nothing else can take hold of `control`.
    fn holds(&self, control: Control) -> bool {
        match (*self, control) {
            (Grab::Button { action, .. }, Control::Button(other)) => action == other,
            (Grab::Slider { slider, .. }, Control::Slider(other, _)) => slider == other,
            (Grab::Overview { deck, .. }, Control::Overview(other, _)) => deck == other,
            (Grab::Waveform { deck, .. }, Control::Waveform(other, _)) => deck == other,
            // One track is dragged at a time.
            (Grab::Row { .. }, Control::BrowserRow(_)) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Held {
    pointer: PointerId,
    /// Where the pointer is now.
    at: (f32, f32),
    grab: Grab,
}

/// What every pointer is holding, in the order they took hold.
#[derive(Debug, Default)]
pub struct Grabs {
    held: Vec<Held>,
}

impl Grabs {
    /// `pointer` takes hold of something, instead of what it held.
    pub fn take(&mut self, pointer: PointerId, at: (f32, f32), grab: Grab) {
        self.held.retain(|h| h.pointer != pointer);
        self.held.push(Held { pointer, at, grab });
    }

    /// Some pointer already has `control`.
    pub fn holds(&self, control: Control) -> bool {
        self.held.iter().any(|h| h.grab.holds(control))
    }

    pub fn get(&self, pointer: PointerId) -> Option<Grab> {
        let held = self.held.iter().find(|h| h.pointer == pointer)?;
        Some(held.grab)
    }

    /// `pointer` moved. Returns whether it holds anything.
    pub fn moved(&mut self, pointer: PointerId, at: (f32, f32)) -> bool {
        match self.held.iter_mut().find(|h| h.pointer == pointer) {
            Some(held) => {
                held.at = at;
                true
            }
            None => false,
        }
    }

    /// Change what `pointer` holds, if it holds something.
    pub fn set(&mut self, pointer: PointerId, grab: Grab) {
        if let Some(held) = self.held.iter_mut().find(|h| h.pointer == pointer) {
            held.grab = grab;
        }
    }

    /// `pointer` lets go.
    pub fn release(&mut self, pointer: PointerId) -> Option<Grab> {
        let index = self.held.iter().position(|h| h.pointer == pointer)?;
        Some(self.held.remove(index).grab)
    }

    pub fn pointers(&self) -> Vec<PointerId> {
        self.held.iter().map(|h| h.pointer).collect()
    }

    /// The buttons being held, to draw them pressed.
    pub fn buttons(&self) -> Vec<UiAction> {
        self.held
            .iter()
            .filter_map(|h| match h.grab {
                Grab::Button { action, .. } => Some(action),
                _ => None,
            })
            .collect()
    }

    /// The buttons whose next repeat is due at `now`, with when the one after is.
    pub fn due(&mut self, now: Instant, interval: std::time::Duration) -> Vec<UiAction> {
        let mut due = Vec::new();
        for held in &mut self.held {
            if let Grab::Button {
                action,
                next_repeat,
            } = &mut held.grab
            {
                if action.repeats() && now >= *next_repeat {
                    *next_repeat = now + interval;
                    due.push(*action);
                }
            }
        }
        due
    }

    /// The track being dragged from the browser, and where it is.
    pub fn dragged_track(&self) -> Option<(i64, (f32, f32))> {
        self.held.iter().find_map(|h| match h.grab {
            Grab::Row {
                track,
                dragging: true,
                ..
            } => Some((track, h.at)),
            _ => None,
        })
    }

    /// The roll still held on `deck`, the last one pressed if there are more.
    fn roll(&self, deck: DeckId) -> Option<UiAction> {
        self.held.iter().rev().find_map(|h| match h.grab {
            Grab::Button {
                action: action @ UiAction::Roll(d, _),
                ..
            } if d == deck => Some(action),
            _ => None,
        })
    }

    /// `pointer` is about to let go of a roll on `deck`. A deck has one roll at a time,
    /// the last one pressed.
    pub fn roll_after(&self, pointer: PointerId, deck: DeckId) -> RollAfter {
        let released = match self.get(pointer) {
            Some(Grab::Button { action, .. }) => Some(action),
            _ => None,
        };
        let others = Self {
            held: self
                .held
                .iter()
                .filter(|h| h.pointer != pointer)
                .copied()
                .collect(),
        };
        match others.roll(deck) {
            None => RollAfter::Ends,
            Some(_) if self.roll(deck) != released => RollAfter::CarriesOn,
            Some(other) => RollAfter::Becomes(other),
        }
    }
}

/// What lifting a finger off a roll pad does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RollAfter {
    /// No other is held.
    Ends,
    /// A later one took over already.
    CarriesOn,
    /// An earlier one is still held.
    Becomes(UiAction),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ONE: PointerId = PointerId::Touch(1);
    const TWO: PointerId = PointerId::Touch(2);
    const AT: (f32, f32) = (0.0, 0.0);

    fn fader(deck: DeckId) -> Grab {
        Grab::Slider {
            slider: Slider::Fader(deck),
            drag: Drag::Knob,
            from_y: 0.0,
            from_unit: 0.0,
        }
    }

    fn button(action: UiAction) -> Grab {
        Grab::Button {
            action,
            next_repeat: Instant::now(),
        }
    }

    #[test]
    fn two_fingers_hold_two_faders() {
        let mut grabs = Grabs::default();
        grabs.take(ONE, AT, fader(DeckId::A));
        grabs.take(TWO, AT, fader(DeckId::B));
        let slider = |pointer| match grabs.get(pointer) {
            Some(Grab::Slider { slider, .. }) => Some(slider),
            _ => None,
        };
        assert_eq!(slider(ONE), Some(Slider::Fader(DeckId::A)));
        assert_eq!(slider(TWO), Some(Slider::Fader(DeckId::B)));
        // A third finger can't take either, however it is drawn.
        let fader_a = Control::Slider(Slider::Fader(DeckId::A), Drag::Knob);
        assert!(grabs.holds(fader_a));
        assert!(grabs.release(ONE).is_some());
        assert!(!grabs.holds(fader_a));
        assert!(grabs.get(TWO).is_some());
        assert!(grabs.release(ONE).is_none());
    }

    #[test]
    fn waveforms_are_held_per_deck() {
        let mut grabs = Grabs::default();
        let grab = Grab::Waveform {
            deck: DeckId::A,
            frames_per_pixel: 1.0,
            last_x: 0.0,
            vertical: false,
            moved: true,
        };
        grabs.take(ONE, AT, grab);
        // Whatever the zoom.
        assert!(grabs.holds(Control::Waveform(DeckId::A, 99.0)));
        assert!(!grabs.holds(Control::Waveform(DeckId::B, 1.0)));
    }

    #[test]
    fn each_held_button_repeats_by_itself() {
        let mut grabs = Grabs::default();
        let (up, down) = (
            UiAction::Nudge(DeckId::A, 0.1),
            UiAction::Nudge(DeckId::B, -0.1),
        );
        grabs.take(ONE, AT, button(up));
        grabs.take(TWO, AT, button(down));
        assert_eq!(grabs.buttons(), [up, down]);
        let now = Instant::now() + Duration::from_secs(1);
        let interval = Duration::from_millis(50);
        assert_eq!(grabs.due(now, interval), [up, down]);
        assert!(grabs.due(now, interval).is_empty());
        assert_eq!(grabs.due(now + interval, interval), [up, down]);
    }

    #[test]
    fn the_last_roll_pressed_wins() {
        let roll = |beats| UiAction::Roll(DeckId::A, beats);
        let mut grabs = Grabs::default();
        grabs.take(ONE, AT, button(roll(1.0)));
        assert_eq!(grabs.roll_after(ONE, DeckId::A), RollAfter::Ends);
        grabs.take(TWO, AT, button(roll(0.5)));
        assert_eq!(grabs.roll_after(ONE, DeckId::A), RollAfter::CarriesOn);
        assert_eq!(
            grabs.roll_after(TWO, DeckId::A),
            RollAfter::Becomes(roll(1.0))
        );
        // Another deck's roll is its own.
        grabs.take(ONE, AT, button(UiAction::Roll(DeckId::B, 1.0)));
        assert_eq!(grabs.roll_after(TWO, DeckId::A), RollAfter::Ends);
    }

    #[test]
    fn a_dragged_track_follows_its_finger() {
        let mut grabs = Grabs::default();
        let row = |dragging| Grab::Row {
            track: 7,
            from: AT,
            dragging,
        };
        grabs.take(ONE, AT, row(false));
        assert_eq!(grabs.dragged_track(), None);
        grabs.set(ONE, row(true));
        assert!(grabs.moved(ONE, (5.0, 6.0)));
        assert!(!grabs.moved(TWO, (50.0, 60.0)));
        assert_eq!(grabs.dragged_track(), Some((7, (5.0, 6.0))));
        assert!(grabs.holds(Control::BrowserRow(3)));
    }
}
