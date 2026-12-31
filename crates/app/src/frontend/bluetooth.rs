// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The list of Bluetooth controllers nearby, to pick one from. On Linux and Windows:
//! Apple's systems have a window of their own for it.

use dj_control::{BluetoothDevice, BluetoothNews, BluetoothState, ControlRequest};
use dj_ui::{Align, Rect};

use super::painter::Painter;
use super::theme::th;
use super::*;

/// Most controllers shown at once; more scroll.
const MOST_ROWS: usize = 5;

/// The list while it is open.
#[derive(Default)]
pub struct BluetoothPicker {
    devices: Vec<BluetoothDevice>,
    chosen: usize,
    off: bool,
    problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BluetoothAction {
    /// Connect the controller in this place in the list, or disconnect it if it is
    /// connected.
    Pick(usize),
    Close,
    /// A click on the panel that hits nothing: keeps it open.
    Nothing,
}

impl BluetoothPicker {
    fn connecting(&self) -> bool {
        let mut states = self.devices.iter().map(|d| d.state);
        states.any(|s| s == BluetoothState::Connecting)
    }

    /// What picking a place in the list asks for. One controller connects at a time.
    fn request(&self, place: usize) -> Option<ControlRequest> {
        let device = self.devices.get(place)?;
        match device.state {
            _ if self.connecting() => None,
            BluetoothState::Connected => {
                Some(ControlRequest::BluetoothDisconnect(device.id.clone()))
            }
            // One that has gone may be back before the list knows.
            _ => Some(ControlRequest::BluetoothConnect(device.id.clone())),
        }
    }

    /// The line under the heading, and whether it is a warning.
    fn status(&self) -> (&str, bool) {
        match &self.problem {
            _ if self.off => (
                "Bluetooth is off. Turn it on in the system's settings",
                true,
            ),
            Some(problem) => (problem, true),
            None if self.devices.is_empty() => ("Looking for controllers. Turn yours on", false),
            None => ("Pick one. It reconnects by itself after that", false),
        }
    }
}

impl Frontend {
    pub(super) fn open_bluetooth(&mut self) {
        if self.control_requests.is_none() {
            self.notify("MIDI is off (--no-midi).".to_string());
            return;
        }
        self.bluetooth = Some(BluetoothPicker::default());
        self.control_request(ControlRequest::BluetoothList(true));
    }

    pub(super) fn close_bluetooth(&mut self) {
        if self.bluetooth.take().is_some() {
            self.control_request(ControlRequest::BluetoothList(false));
        }
    }

    pub(super) fn bluetooth_action(&mut self, action: BluetoothAction) {
        match action {
            BluetoothAction::Close => self.close_bluetooth(),
            BluetoothAction::Nothing => {}
            BluetoothAction::Pick(place) => {
                let Some(picker) = &mut self.bluetooth else {
                    return;
                };
                picker.chosen = place;
                if let Some(request) = picker.request(place) {
                    picker.problem = None;
                    self.control_request(request);
                }
            }
        }
    }

    pub(super) fn choose_bluetooth(&mut self, by: i32) {
        if let Some(picker) = &mut self.bluetooth {
            let last = picker.devices.len().saturating_sub(1);
            picker.chosen = picker.chosen.saturating_add_signed(by as isize).min(last);
        }
    }

    /// Keys while the list is open: it takes them all.
    pub(super) fn bluetooth_key(&mut self, key: Key) {
        match key {
            Key::Escape => self.close_bluetooth(),
            Key::Up => self.choose_bluetooth(-1),
            Key::Down => self.choose_bluetooth(1),
            Key::Enter | Key::Space => {
                let chosen = self.bluetooth.as_ref().map_or(0, |p| p.chosen);
                self.bluetooth_action(BluetoothAction::Pick(chosen));
            }
            _ => {}
        }
    }

    pub(super) fn bluetooth_news(&mut self, news: BluetoothNews) {
        match (news, &mut self.bluetooth) {
            (BluetoothNews::Devices(devices), Some(picker)) => {
                picker.off = false;
                picker.devices = devices;
            }
            (BluetoothNews::Off, Some(picker)) => {
                *picker = BluetoothPicker {
                    off: true,
                    ..BluetoothPicker::default()
                };
            }
            (BluetoothNews::Failed(why), Some(picker)) => picker.problem = Some(why),
            // Closed while it was connecting.
            (BluetoothNews::Failed(why), None) => {
                self.notify(format!("Bluetooth didn't connect: {why}."));
            }
            (BluetoothNews::Connected { name, .. }, _) => {
                self.close_bluetooth();
                self.notify(format!("{name} is connected over Bluetooth."));
            }
            (BluetoothNews::Devices(_) | BluetoothNews::Off, None) => {}
        }
    }
}

impl Painter {
    pub fn bluetooth(&mut self, layout: &Layout, v: &BluetoothPicker) {
        let action = |a| Control::Button(UiAction::Settings(SettingsAction::Bluetooth(a)));
        self.popup(|p| {
            let screen = Area::new(0.0, 0.0, layout.width, layout.height);
            p.fill(screen, th().scrim);
            p.hit(screen, action(BluetoothAction::Close));

            let row_h = p.px(p.finger(52.0, 64.0));
            let w = p.px(460.0).min(layout.width - p.px(32.0));
            // The same size however many are found, so that nothing jumps.
            let most = MOST_ROWS as f32 * row_h + p.px(112.0);
            let h = most.min(layout.height - p.px(16.0));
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
            p.hit(panel, action(BluetoothAction::Nothing));

            let (head, list) = panel
                .inset(p.px(20.0))
                .split_top(p.px(p.finger(48.0, 56.0)), p.px(14.0));
            let (title, status) = head.split_top(p.px(p.finger(26.0, 34.0)), 0.0);
            let (close, heading) = title.split_right(p.px(52.0), p.px(12.0));
            p.bold(
                heading,
                "Bluetooth controllers",
                16.0,
                th().strong_text,
                Align::Left,
            );
            let (text, warn) = v.status();
            let ink = match warn {
                true => th().warning,
                false => th().soft_text,
            };
            p.label(status, text, 11.0, ink, Align::Left);
            let close = Area::new(close.x, close.y, close.width, p.px(p.finger(26.0, 44.0)));
            let close_label = match p.touch {
                true => "Done",
                false => "Esc",
            };
            p.tiered(p.quiet_tier(), |p| {
                p.button(
                    close,
                    close_label,
                    false,
                    th().text,
                    UiAction::Settings(SettingsAction::Bluetooth(BluetoothAction::Close)),
                )
            });
            p.fill(
                Area::new(list.x, list.y - p.px(7.0), list.width, p.px(1.0)),
                th().line,
            );

            let fit = ((list.height / row_h) as usize).max(1);
            let first = (v.chosen + 1).saturating_sub(fit);
            for (i, device) in v.devices.iter().enumerate().skip(first).take(fit) {
                let y = list.y + row_h * (i - first) as f32;
                let area = Area::new(list.x, y, list.width, row_h);
                p.bluetooth_row(area, i, device, i == v.chosen, v.connecting());
            }
        });
    }

    fn bluetooth_row(
        &mut self,
        area: Area,
        place: usize,
        device: &BluetoothDevice,
        chosen: bool,
        busy: bool,
    ) {
        let pick = UiAction::Settings(SettingsAction::Bluetooth(BluetoothAction::Pick(place)));
        let gap = self.px(2.0);
        let card = Area::new(area.x, area.y + gap, area.width, area.height - 2.0 * gap);
        if chosen {
            self.rounded(card, self.px(6.0), th().selected_row.with_alpha(0.6));
        }
        let (button, words) = card
            .inset_x(self.px(12.0))
            .split_right(self.px(96.0), self.px(12.0));
        let (name, state) = words.split_top(words.height * 0.55, 0.0);
        let (text, state_ink, name_ink) = match device.state {
            BluetoothState::Nearby => ("Nearby", th().soft_text, th().text),
            BluetoothState::Connecting => ("Connecting…", th().warning, th().text),
            BluetoothState::Connected => ("Connected", th().play, th().strong_text),
            BluetoothState::Gone => ("Not answering any more", th().dim_text, th().soft_text),
        };
        self.bold(name, &device.name, 12.5, name_ink, Align::Left);
        self.label(state, text, 10.5, state_ink, Align::Left);
        let label = match device.state {
            BluetoothState::Connected => "Disconnect",
            _ => "Connect",
        };
        if busy {
            return;
        }
        let h = self.px(self.finger(26.0, 44.0));
        let button = Area::new(
            button.x,
            button.y + (button.height - h) / 2.0,
            button.width,
            h,
        );
        self.tiered(self.quiet_tier(), |p| {
            p.button(button, label, false, th().text, pick)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(states: &[BluetoothState]) -> BluetoothPicker {
        let device = |(i, &state): (usize, &BluetoothState)| BluetoothDevice {
            id: i.to_string(),
            name: format!("Controller {i}"),
            state,
        };
        BluetoothPicker {
            devices: states.iter().enumerate().map(device).collect(),
            ..BluetoothPicker::default()
        }
    }

    #[test]
    fn picking_connects_or_disconnects_one_at_a_time() {
        let list = picker(&[BluetoothState::Connected, BluetoothState::Nearby]);
        assert_eq!(
            list.request(0),
            Some(ControlRequest::BluetoothDisconnect("0".into()))
        );
        assert_eq!(
            list.request(1),
            Some(ControlRequest::BluetoothConnect("1".into()))
        );
        assert_eq!(list.request(2), None);
        let busy = picker(&[BluetoothState::Connecting, BluetoothState::Nearby]);
        assert_eq!(busy.request(1), None);
    }
}
