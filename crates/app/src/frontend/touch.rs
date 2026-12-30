// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What fingers do that a mouse does otherwise: scrolling the track list, long presses in
//! place of right clicks, and the on-screen keyboard. Also what a phone's shell offers.

use std::path::Path;
use std::time::{Duration, Instant};

use dj_engine::{DECKS, DeckId};
use dj_ui::PointerId;

use super::grabs::Grab;
use super::touch_layout::Opened;
use super::{Control, Drag, Frontend, KNOB_TRAVEL, SideView, UiAction, ZOOM_RANGE};
use crate::browser::Filter;
use crate::settings::{DisplayMode, TouchView};

/// What a deck on a phone shows where a tablet has room for everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeckTool {
    #[default]
    Pads,
    /// All of them, to pick one.
    Pick,
    Loop,
    Eq,
    Fx,
    Main,
}

/// Buttons only the touch layout has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchAction {
    /// Show the library, or the decks again.
    Library,
    Fx,
    /// The controls on screen, or the controller's view.
    View,
    /// What a phone playing on a controller has besides waveforms.
    Menu,
    Tool(DeckId, DeckTool),
    /// The next hot cue tapped is edited (a right click elsewhere).
    EditCue(DeckId),
    /// Show the library to load this deck.
    LoadTo(DeckId),
}

/// The touch layout's own state.
#[derive(Debug, Default)]
pub struct TouchState {
    pub opened: Opened,
    /// The waveforms last drawn run downwards.
    pub vertical: bool,
    /// The controls are on screen, or not, whatever the settings say: until a controller
    /// is connected or gone.
    pub controls: Option<bool>,
    pub tools: [DeckTool; DECKS],
    pub edit_armed: [bool; DECKS],
    /// Sidebar rows scrolled out at the top, and how many more there are to scroll.
    pub side_scroll: usize,
    pub side_hidden: usize,
    /// The sidebar row height last drawn.
    pub side_row: f32,
    swipe: Option<Swipe>,
    fling: Option<Fling>,
}

/// A finger moving a list: where it was last, when, and how fast (pixels a second).
#[derive(Debug, Clone, Copy)]
struct Swipe {
    y: f32,
    at: Instant,
    speed: f32,
}

/// A list still moving after the finger left it.
#[derive(Debug, Clone, Copy)]
struct Fling {
    side: bool,
    speed: f32,
    /// Pixels not yet scrolled (less than a row).
    over: f32,
    at: Instant,
}

/// A finger at rest this long before it lifts doesn't fling.
const REST: Duration = Duration::from_millis(80);
/// How quickly a fling slows (per second), and the speed it ends at (logical pixels a
/// second).
const FLING_DRAG: f32 = 2.6;
const FLING_END: f32 = 60.0;
/// Closest two fingers count as apart when zooming, in pixels.
const LEAST_SPAN: f32 = 20.0;
/// Finger travel (logical pixels) that moves on by one setting.
const SETTING_DRAG: f32 = 44.0;

/// A fader's place along its travel for a pointer at `at`.
fn along(drag: Drag, (x, y): (f32, f32)) -> f32 {
    match drag {
        Drag::Vertical {
            inverted,
            top,
            travel,
        } => {
            let down = (y - top) / travel.max(1.0);
            match inverted {
                true => down,
                false => 1.0 - down,
            }
        }
        Drag::Horizontal { left, travel } => (x - left) / travel.max(1.0),
        Drag::Knob => 0.0,
    }
}

/// Where a pointer that took hold of a slider (then at `from_unit`) at `from` and is now
/// at `at` puts it. The mouse has the fader's cap follow it; a finger moves it by as much
/// as it moves, so touching a fader never makes it jump.
pub fn slider_unit(
    pointer: PointerId,
    drag: Drag,
    from_unit: f32,
    from: (f32, f32),
    at: (f32, f32),
    scale: f32,
) -> f32 {
    let unit = match (drag, pointer) {
        (Drag::Knob, _) => from_unit + (from.1 - at.1) / (KNOB_TRAVEL * scale),
        (_, PointerId::Touch(_)) => from_unit + along(drag, at) - along(drag, from),
        (_, PointerId::Mouse) => along(drag, at),
    };
    unit.clamp(0.0, 1.0)
}

/// How long a finger stays put to open a menu, as iOS has it.
pub const LONG_PRESS: Duration = Duration::from_millis(500);

/// No files can be dropped on the window; folders are picked instead.
pub const PICKS_FOLDERS: bool = cfg!(any(target_os = "ios", target_os = "android"));

pub const NO_TRACKS: &str = match PICKS_FOLDERS {
    true => {
        "No tracks yet. Put some in this app's folder in Files, or press Add folder (USB drives \
         too)."
    }
    false => {
        "No tracks yet. The library scans ~/Music and USB drives. Drop a folder on the window to \
         add it, or a file to load it."
    }
};

pub const ADDING_FOLDERS: &str = match PICKS_FOLDERS {
    true => "Add one with ADD FOLDER, in the browser",
    false => "Drop a folder on the window to add it",
};

/// How a Bluetooth controller is connected here.
pub const BLUETOOTH: &str = match (cfg!(target_os = "macos"), cfg!(target_os = "linux")) {
    (true, _) => "Turn the controller on, then press Connect beside it in the list",
    (_, true) => "Turn the controller on, then press Connect. It reconnects by itself after that",
    _ => "Turn the controller on, then pick it in the list. It stays connected",
};

/// A track row was pressed at `from` and the pointer has moved to `at`: what it holds now.
/// A finger moving up or down scrolls; sideways it takes the track along.
pub fn row_moved(pointer: PointerId, track: i64, from: (f32, f32), at: (f32, f32)) -> Grab {
    let upright = (at.1 - from.1).abs() > (at.0 - from.0).abs();
    match pointer {
        PointerId::Touch(_) if upright => Grab::List {
            from_y: from.1,
            side: false,
        },
        _ => Grab::Row {
            track,
            from,
            dragging: true,
        },
    }
}

fn span(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1).max(LEAST_SPAN)
}

/// Whole rows scrolled by dragging from `from_y` to `y`, and where the next row counts
/// from.
fn rows_dragged(from_y: f32, y: f32, row_height: f32) -> (i32, f32) {
    let rows = ((from_y - y) / row_height.max(1.0)).trunc();
    (rows as i32, from_y - rows * row_height.max(1.0))
}

impl Frontend {
    /// A finger is dragging the track list.
    pub(super) fn drag_list(&mut self, pointer: PointerId, from_y: f32, side: bool, y: f32) {
        // Not a double tap any more.
        self.last_row_click = None;
        let now = Instant::now();
        let swipe = self.touch.swipe.get_or_insert(Swipe {
            y: from_y,
            at: now,
            speed: 0.0,
        });
        let time = (now - swipe.at).as_secs_f32();
        if time > 0.001 {
            swipe.speed = 0.4 * swipe.speed + 0.6 * (swipe.y - y) / time;
            swipe.y = y;
            swipe.at = now;
        }
        let Some(height) = self.list_row(side) else {
            return;
        };
        let (rows, from_y) = rows_dragged(from_y, y, height);
        if rows != 0 {
            self.scroll_list(side, rows);
            self.grabs.set(pointer, Grab::List { from_y, side });
        }
    }

    /// The height of the track list's rows, or the sidebar's.
    fn list_row(&self, side: bool) -> Option<f32> {
        if side {
            return Some(self.touch.side_row).filter(|h| *h > 0.0);
        }
        self.hits.iter().find_map(|h| match h.control {
            Control::BrowserRow(_) => Some(h.area.height),
            _ => None,
        })
    }

    fn scroll_list(&mut self, side: bool, rows: i32) {
        if !side {
            self.browser.scroll_by(rows, self.browser_visible);
            return;
        }
        let most = self.touch.side_scroll + self.touch.side_hidden;
        let wanted = self.touch.side_scroll as i64 + i64::from(rows);
        let scroll = wanted.clamp(0, most as i64) as usize;
        self.touch.side_hidden = most - scroll;
        self.touch.side_scroll = scroll;
    }

    /// A finger left a list: it carries on if the finger was moving.
    fn fling(&mut self, side: bool) {
        let Some(swipe) = self.touch.swipe.take() else {
            return;
        };
        if swipe.at.elapsed() < REST && swipe.speed.abs() > FLING_END * self.scale {
            self.touch.fling = Some(Fling {
                side,
                speed: swipe.speed,
                over: 0.0,
                at: Instant::now(),
            });
        }
    }

    /// Carry on a list that is still moving.
    pub(super) fn keep_flinging(&mut self) {
        let Some(mut fling) = self.touch.fling.take() else {
            return;
        };
        let Some(height) = self.list_row(fling.side) else {
            return;
        };
        let now = Instant::now();
        let time = (now - fling.at).as_secs_f32().min(0.1);
        fling.at = now;
        fling.over += fling.speed * time;
        fling.speed *= (-FLING_DRAG * time).exp();
        let rows = (fling.over / height).trunc();
        fling.over -= rows * height;
        if rows != 0.0 {
            self.scroll_list(fling.side, rows as i32);
        }
        if fling.speed.abs() > FLING_END * self.scale {
            self.touch.fling = Some(fling);
        }
    }

    /// How far (pixels) a pointer moves before it is dragging. Fingers never rest quite
    /// still.
    pub(super) fn slop(&self, pointer: PointerId) -> f32 {
        match pointer {
            PointerId::Mouse => super::DRAG_START,
            PointerId::Touch(_) => super::DRAG_START * self.scale.max(1.0),
        }
    }

    /// A finger came down on `control`. What it does when lifted or moved is different
    /// from a mouse's click for some: returns whether this is one of them.
    pub(super) fn finger_down(
        &mut self,
        pointer: PointerId,
        control: Control,
        at: (f32, f32),
    ) -> bool {
        let moving = self.touch.fling.take().map(|f| f.side);
        self.touch.swipe = None;
        let from_y = at.1;
        let grab = match control {
            // Stops the list, and nothing else.
            Control::BrowserRow(_) | Control::BrowserList if moving == Some(false) => Grab::List {
                from_y,
                side: false,
            },
            Control::BrowserRow(row) => {
                let Some(track) = self.browser.rows().nth(row).map(|t| t.id) else {
                    return true;
                };
                Grab::Row {
                    track,
                    from: at,
                    dragging: false,
                }
            }
            Control::BrowserSource(_) | Control::BrowserView(_) | Control::Collection(_) => {
                match moving {
                    Some(true) => Grab::List { from_y, side: true },
                    _ => Grab::Side { control, from_y },
                }
            }
            Control::Sidebar => Grab::List { from_y, side: true },
            Control::Button(
                action @ UiAction::Settings(
                    super::SettingsAction::Select(_) | super::SettingsAction::Nothing,
                ),
            ) => {
                self.press(action);
                Grab::Settings { from_y }
            }
            Control::Waveform(deck, _) => {
                let Some(other) = self.grabs.waveform_finger(deck) else {
                    return false;
                };
                // Two fingers on a waveform zoom; the first lets go of the record.
                let Some(first) = self.grabs.at(other) else {
                    return false;
                };
                self.pointer_cancel(other);
                let grab = Grab::Pinch {
                    from_span: span(first, at),
                    from_zoom: self.zoom_seconds,
                };
                self.grabs.take(other, first, grab);
                grab
            }
            _ => return false,
        };
        self.grabs.take(pointer, at, grab);
        true
    }

    /// Two fingers are spreading or closing.
    pub(super) fn pinch(&mut self, from_span: f32, from_zoom: f64) {
        if let Some((a, b)) = self.grabs.pinching() {
            let zoom = from_zoom * f64::from(from_span) / f64::from(span(a, b));
            self.zoom_seconds = zoom.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        }
    }

    pub(super) fn drag_settings(&mut self, pointer: PointerId, from_y: f32, y: f32) {
        let (rows, from_y) = rows_dragged(from_y, y, SETTING_DRAG * self.scale);
        if rows != 0 {
            self.settings_open = self.settings_open.map(|row| row.moved(rows));
            self.grabs.set(pointer, Grab::Settings { from_y });
        }
    }

    /// A finger is lifting off `grab`.
    pub(super) fn finger_up(&mut self, grab: Grab) {
        match grab {
            Grab::List { side, .. } => self.fling(side),
            Grab::Side { control, .. } => self.pick_source(control),
            Grab::Row {
                track,
                dragging: false,
                ..
            } => self.tap_track(track),
            _ => {}
        }
    }

    /// Choose a track; tapped twice, load it.
    fn tap_track(&mut self, track: i64) {
        let Some(row) = self.browser.rows().position(|t| t.id == track) else {
            return;
        };
        self.browser.search_focused = false;
        self.browser.select_row(row);
        let double = self
            .last_row_click
            .is_some_and(|(last, at)| last == row && at.elapsed() < super::ROW_DOUBLE_CLICK);
        self.last_row_click = match double {
            true => None,
            false => Some((row, Instant::now())),
        };
        if double {
            self.load_selected(self.selected);
        }
    }

    /// Show what a line of the sidebar stands for.
    pub(super) fn pick_source(&mut self, control: Control) {
        match control {
            Control::BrowserSource(index) => {
                let source = index
                    .checked_sub(1)
                    .and_then(|i| self.browser.sources.get(i));
                let filter = match source {
                    Some(source) => Filter::Folder(source.path.clone()),
                    None => Filter::All,
                };
                self.finish_naming();
                self.delete_armed = false;
                self.browser.set_filter(filter);
            }
            Control::BrowserView(view) => {
                self.finish_naming();
                self.delete_armed = false;
                match view {
                    SideView::Matching => self.browser.set_filter(Filter::Matching),
                    SideView::History => self.browser.set_filter(Filter::History),
                    SideView::Session(i) => {
                        if let Some(start) = self.browser.sessions.get(i).map(|s| s.start) {
                            self.show_session(start);
                        }
                    }
                }
            }
            Control::Collection(index) => {
                if let Some(collection) = self.browser.collections.get(index).cloned() {
                    let naming = self.naming.as_ref().map(|(id, _)| *id);
                    if naming == Some(collection.id) {
                        return;
                    }
                    self.finish_naming();
                    self.delete_armed = false;
                    self.show_collection(collection.id, collection.kind);
                }
            }
            _ => {}
        }
    }

    pub(super) fn touch_action(&mut self, action: TouchAction) {
        match action {
            TouchAction::Library => {
                self.touch.opened.library = !self.touch.opened.library;
                if !self.touch.opened.library {
                    self.browser.search_focused = false;
                    self.browser_focus = false;
                    self.finish_naming();
                    self.menu = None;
                }
            }
            TouchAction::Menu => self.touch.opened.menu = !self.touch.opened.menu,
            TouchAction::View => self.touch.controls = Some(self.controller_view()),
            TouchAction::Fx => self.touch.opened.fx = !self.touch.opened.fx,
            TouchAction::Tool(deck, tool) => {
                self.touch.tools[deck.index()] = tool;
                self.disarm(deck);
            }
            TouchAction::EditCue(deck) => {
                let armed = !self.touch.edit_armed[deck.index()];
                self.disarm(deck);
                self.touch.edit_armed[deck.index()] = armed;
            }
            TouchAction::LoadTo(deck) => {
                self.selected = deck;
                self.touch.opened.library = true;
            }
        }
    }

    fn touch_layout(&self) -> bool {
        self.settings.display_mode == DisplayMode::Touch
    }

    /// A controller that does something is connected.
    fn playing_on_controller(&self) -> bool {
        self.midi
            .as_ref()
            .is_some_and(|m| m.built_in || m.learned > 0)
    }

    /// The touch layout leaves the controls to the controller.
    pub(super) fn controller_view(&self) -> bool {
        // What is learned is picked on screen.
        if self.learning.is_some() {
            return false;
        }
        match (self.touch.controls, self.settings.touch_view) {
            (Some(controls), _) => !controls,
            (None, TouchView::Auto) => self.playing_on_controller(),
            (None, view) => view == TouchView::Controller,
        }
    }

    /// The button that brings the controls on screen, where there are two views to choose
    /// from: whether they are.
    pub(super) fn view_button(&self) -> Option<bool> {
        let controller = self.controller_view();
        let choice = controller || self.playing_on_controller();
        (choice && self.learning.is_none()).then_some(!controller)
    }

    /// The browse knob was turned. A library out of sight comes into it first: nothing is
    /// chosen unseen.
    pub(super) fn browse(&mut self, steps: i32) {
        self.browser_focus = true;
        if self.show_library() {
            return;
        }
        self.browser.move_selection(steps, self.browser_visible);
    }

    /// The browse knob was pressed: to the library, or back to the decks.
    pub(super) fn browse_press(&mut self) {
        if self.touch_layout() {
            self.touch_action(TouchAction::Library);
            self.browser_focus = self.touch.opened.library;
            return;
        }
        self.browser_focus = !self.browser_focus;
    }

    pub(super) fn browse_back(&mut self) {
        if self.touch_layout() && self.touch.opened.library {
            self.touch_action(TouchAction::Library);
        }
        self.browser_focus = false;
    }

    /// Open the touch layout's library: returns whether it was closed.
    pub(super) fn show_library(&mut self) -> bool {
        self.touch_layout() && !std::mem::replace(&mut self.touch.opened.library, true)
    }

    /// Nothing is waiting for a pad to be tapped.
    fn disarm(&mut self, deck: DeckId) {
        let pads = &mut self.decks[deck.index()].pads;
        pads.delete_armed = false;
        pads.mode_armed = false;
        self.touch.edit_armed[deck.index()] = false;
    }

    /// EDIT was pressed, and now hot cue `slot`: returns whether it was.
    pub(super) fn edit_armed_cue(&mut self, deck: DeckId, slot: usize) -> bool {
        if !std::mem::take(&mut self.touch.edit_armed[deck.index()]) {
            return false;
        }
        let pad = self
            .hits
            .iter()
            .find(|h| h.control == Control::Pad(deck, slot));
        let at = pad.map_or((0.0, 0.0), |h| (h.area.x, h.area.y));
        if !self.decks[deck.index()].saved_cues[slot].is_set() {
            self.notify("That cue isn't set: there's nothing to edit.".to_string());
        }
        self.edit_cue(deck, slot, at);
        true
    }

    /// Open the menu of a track a finger has rested on. Only tracks: holding a pad, CUE or
    /// nudge already means something.
    pub(super) fn check_long_press(&mut self) {
        if let Some((pointer, (x, y))) = self.grabs.long_pressed(LONG_PRESS) {
            self.pointer_cancel(pointer);
            self.last_row_click = None;
            self.secondary_down(x, y);
        }
    }

    pub(super) fn typing(&self) -> bool {
        self.browser.search_focused || self.naming.is_some() || self.cue_editor.is_some()
    }

    pub(super) fn pick_folder(&mut self) {
        match dj_platform::shell() {
            Some(shell) => (shell.pick_folder)(),
            None => self.notify("Folders can't be picked here.".to_string()),
        }
    }

    /// Let the user connect a Bluetooth MIDI controller. Once connected it is a MIDI
    /// port, found like a plugged-in one.
    pub(super) fn connect_bluetooth(&mut self) {
        if let Some(shell) = dj_platform::shell() {
            (shell.connect_bluetooth)();
            return;
        }
        #[cfg(target_os = "linux")]
        if self.control_requests.is_some() {
            self.notify("Looking for a Bluetooth controller…".to_string());
            self.control_request(dj_control::ControlRequest::ConnectBluetooth);
        } else {
            self.notify("MIDI is off (--no-midi).".to_string());
        }
        #[cfg(not(target_os = "linux"))]
        {
            #[cfg(target_os = "macos")]
            let shown = dj_platform::show_bluetooth_midi();
            #[cfg(not(target_os = "macos"))]
            let shown = false;
            if !shown {
                self.notify("Couldn't open the list of Bluetooth controllers.".to_string());
            }
        }
    }

    /// Stop using the folder picked last, if there is one.
    pub(super) fn forget_folder(&mut self) -> bool {
        let forgotten = dj_platform::shell().is_some_and(|shell| (shell.forget_folder)());
        if forgotten {
            self.notify("The folder added last is no longer scanned.".to_string());
        }
        forgotten
    }

    /// Open the file manager on the folder holding `path`.
    pub(super) fn show_in_folder(&mut self, path: &Path) {
        let Some(folder) = path.parent() else {
            return;
        };
        if let Err(err) = dj_platform::show_folder(folder) {
            tracing::warn!("{}: {err}", folder.display());
            self.notify(format!("Couldn't show {}: {err}.", folder.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingers_scroll_and_carry() {
        let finger = PointerId::Touch(1);
        let from = (100.0, 100.0);
        let moved = |pointer, at| row_moved(pointer, 7, from, at);
        assert!(matches!(moved(finger, (102.0, 80.0)), Grab::List { .. }));
        let carries = |grab| matches!(grab, Grab::Row { dragging: true, .. });
        assert!(carries(moved(finger, (120.0, 98.0))));
        // The mouse has a wheel.
        assert!(carries(moved(PointerId::Mouse, (102.0, 80.0))));
    }

    #[test]
    fn fingers_move_faders_without_jumps() {
        let fader = Drag::Vertical {
            inverted: false,
            top: 100.0,
            travel: 200.0,
        };
        let unit = |pointer, from, at| slider_unit(pointer, fader, 0.5, from, at, 1.0);
        let finger = PointerId::Touch(1);
        let (low, higher) = ((5.0, 290.0), (5.0, 270.0));
        // Wherever it is touched it stays, and then moves as far as the finger.
        assert_eq!(unit(finger, low, low), 0.5);
        assert!((unit(finger, low, higher) - 0.6).abs() < 1e-5);
        assert_eq!(unit(finger, low, (5.0, -900.0)), 1.0);
        // The mouse takes it along.
        assert!((unit(PointerId::Mouse, low, low) - 0.05).abs() < 1e-5);
        let across = Drag::Horizontal {
            left: 0.0,
            travel: 100.0,
        };
        let moved = slider_unit(finger, across, 0.5, (90.0, 0.0), (70.0, 50.0), 1.0);
        assert!((moved - 0.3).abs() < 1e-5);
    }

    #[test]
    fn scrolling_adds_up_to_whole_rows() {
        assert_eq!(rows_dragged(100.0, 85.0, 20.0), (0, 100.0));
        assert_eq!(rows_dragged(100.0, 55.0, 20.0), (2, 60.0));
        // Dragging down brings earlier rows.
        assert_eq!(rows_dragged(100.0, 125.0, 20.0), (-1, 120.0));
    }
}
