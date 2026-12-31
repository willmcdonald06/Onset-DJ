// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bluetooth LE MIDI where the system doesn't do it for us. Not RT-safe.
//!
//! macOS and iOS list Bluetooth controllers in a window of their own and make a connected
//! one an ordinary MIDI port. On Linux ([`linux`]) and Windows ([`windows`]) the app finds,
//! connects and talks to them itself. What both share is here: the list to pick from,
//! reconnecting, and packing MIDI into Bluetooth packets.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::{BluetoothDevice, BluetoothNews, BluetoothState};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

pub(crate) use system::{BlePort, open, port_names, remember_in};

/// What port names end in, as on macOS.
const SUFFIX: &str = " Bluetooth";
/// How often the list to pick from is brought up to date.
const LOOK_INTERVAL: Duration = Duration::from_millis(500);
/// A controller not heard for this long is shown as gone.
const GONE_AFTER: Duration = Duration::from_secs(10);
/// How often to look for a known controller that has been switched on again.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(10);
/// What to call a controller that doesn't say its name.
const NAMELESS: &str = "MIDI controller";
const NO_ANSWER: &str = "no answer. Is another device using it?";

/// The smallest packet every controller takes.
const MIN_PACKET: usize = 20;
/// Longer SysEx than any controller sends: drop it rather than grow forever.
const MAX_SYSEX: usize = 64 * 1024;

/// How many lists are open: nothing reconnects by itself meanwhile.
static PICKING: AtomicUsize = AtomicUsize::new(0);

/// A controller as the system sees it now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    id: String,
    name: String,
    /// Heard just now.
    nearby: bool,
    connected: bool,
}

fn port_name(controller: &str) -> String {
    format!("{controller}{SUFFIX}")
}

/// Whether `name` could be one of [`port_names`].
pub(crate) fn is_port_name(name: &str) -> bool {
    name.ends_with(SUFFIX)
}

enum Command {
    Connect(String),
    Disconnect(String),
}

/// The list of controllers nearby, kept up to date on a thread of its own until this is
/// dropped.
pub(crate) struct Picker {
    commands: mpsc::Sender<Command>,
}

impl Picker {
    /// `news` gets the list, whenever it changes, and how connecting went.
    pub(crate) fn open(news: impl Fn(BluetoothNews) + Send + 'static) -> Self {
        let (commands, inbox) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("bluetooth-picker".into())
            .spawn(move || {
                PICKING.fetch_add(1, Ordering::AcqRel);
                match system::Radio::new() {
                    Ok(radio) => pick(radio, &inbox, &news),
                    Err(err) => {
                        tracing::warn!("no Bluetooth: {err}");
                        news(BluetoothNews::Off);
                    }
                }
                PICKING.fetch_sub(1, Ordering::AcqRel);
            });
        if let Err(err) = spawned {
            tracing::warn!("can't look for Bluetooth controllers: {err}");
        }
        Self { commands }
    }

    /// Connect the controller with this [`BluetoothDevice::id`].
    pub(crate) fn connect(&self, id: String) {
        let _ = self.commands.send(Command::Connect(id));
    }

    /// Disconnect it, and don't reconnect it from now on.
    pub(crate) fn disconnect(&self, id: String) {
        let _ = self.commands.send(Command::Disconnect(id));
    }
}

fn pick(
    mut radio: system::Radio,
    commands: &mpsc::Receiver<Command>,
    news: &dyn Fn(BluetoothNews),
) {
    let mut list = List::default();
    let mut told = None;
    loop {
        let now = match radio.look() {
            Ok(Some(seen)) => {
                list.update(seen, Instant::now());
                BluetoothNews::Devices(list.devices.clone())
            }
            Ok(None) => BluetoothNews::Off,
            Err(err) => {
                tracing::warn!("looking for Bluetooth controllers failed: {err}");
                BluetoothNews::Off
            }
        };
        if told.as_ref() != Some(&now) {
            news(now.clone());
            told = Some(now);
        }
        match commands.recv_timeout(LOOK_INTERVAL) {
            Ok(Command::Connect(id)) => {
                let Some(name) = list.mark(&id, BluetoothState::Connecting) else {
                    continue;
                };
                news(BluetoothNews::Devices(list.devices.clone()));
                tracing::info!("connecting to {name} over Bluetooth");
                match radio.connect(&id) {
                    Ok(port) => {
                        list.mark(&id, BluetoothState::Connected);
                        news(BluetoothNews::Connected { name, port });
                    }
                    Err(why) => {
                        tracing::warn!("can't connect to {name}: {why}");
                        list.mark(&id, BluetoothState::Nearby);
                        news(BluetoothNews::Failed(format!("{name}: {why}")));
                    }
                }
                told = None;
            }
            Ok(Command::Disconnect(id)) => {
                if let Err(why) = radio.disconnect(&id) {
                    tracing::warn!("can't disconnect: {why}");
                    news(BluetoothNews::Failed(why));
                }
                told = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The controllers in the order they were found. None is taken away, so that none moves
/// from under the pointer.
#[derive(Default)]
struct List {
    devices: Vec<BluetoothDevice>,
    heard: Vec<Instant>,
}

impl List {
    fn update(&mut self, seen: Vec<Seen>, now: Instant) {
        for (device, heard) in self.devices.iter_mut().zip(&mut self.heard) {
            let seen = seen.iter().find(|s| s.id == device.id);
            if let Some(seen) = seen {
                device.name.clone_from(&seen.name);
                if seen.nearby || seen.connected {
                    *heard = now;
                }
            }
            device.state = match seen {
                Some(seen) if seen.connected => BluetoothState::Connected,
                _ if now.duration_since(*heard) > GONE_AFTER => BluetoothState::Gone,
                _ => BluetoothState::Nearby,
            };
        }
        for seen in seen {
            let listed = self.devices.iter().any(|d| d.id == seen.id);
            if listed || !(seen.nearby || seen.connected) {
                continue;
            }
            self.devices.push(BluetoothDevice {
                id: seen.id,
                name: seen.name,
                state: match seen.connected {
                    true => BluetoothState::Connected,
                    false => BluetoothState::Nearby,
                },
            });
            self.heard.push(now);
        }
    }

    /// Set a device's state; returns its name.
    fn mark(&mut self, id: &str, state: BluetoothState) -> Option<String> {
        let i = self.devices.iter().position(|d| d.id == id)?;
        self.heard[i] = Instant::now();
        self.devices[i].state = state;
        Some(self.devices[i].name.clone())
    }
}

/// Connects controllers used before whenever they are switched on, while it lives.
pub(crate) struct Reconnect {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::Thread>,
}

impl Reconnect {
    pub(crate) fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("bluetooth-reconnect".into())
            .spawn(move || {
                let mut known = system::Known::new();
                while !stopped.load(Ordering::Acquire) {
                    if PICKING.load(Ordering::Acquire) == 0 {
                        known.reconnect();
                    }
                    std::thread::park_timeout(RECONNECT_INTERVAL);
                }
            });
        let thread = match spawned {
            Ok(handle) => Some(handle.thread().clone()),
            Err(err) => {
                tracing::warn!("Bluetooth controllers won't reconnect: {err}");
                None
            }
        };
        Self { stop, thread }
    }
}

impl Drop for Reconnect {
    fn drop(&mut self) {
        // Not joined: it may be waiting for a controller that isn't there.
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }
}

/// Takes MIDI messages out of Bluetooth packets: a header byte, then messages each led by
/// a timestamp byte. Status bytes may be left out when they repeat, and SysEx may go on in
/// the next packet.
#[derive(Default)]
struct Decoder {
    sysex: Option<Vec<u8>>,
}

impl Decoder {
    fn decode(&mut self, packet: &[u8], out: &mut dyn FnMut(&[u8])) {
        let Some((header, mut rest)) = packet.split_first() else {
            return;
        };
        if header & 0x80 == 0 {
            return;
        }
        let mut running = None;
        while let Some(&first) = rest.first() {
            let mut status = running;
            if first & 0x80 != 0 {
                // The timestamp. A message handled on arrival has no use for it.
                rest = &rest[1..];
                match rest.first() {
                    Some(&byte) if byte & 0x80 != 0 => {
                        rest = &rest[1..];
                        status = Some(byte);
                    }
                    Some(_) => {}
                    None => return,
                }
            } else if let Some(sysex) = &mut self.sysex {
                sysex.push(first);
                rest = &rest[1..];
                if sysex.len() > MAX_SYSEX {
                    self.sysex = None;
                    return;
                }
                continue;
            }
            let Some(status) = status else {
                // Data that belongs to nothing.
                return;
            };
            let length = match status {
                0xF8..=0xFF => {
                    out(&[status]);
                    continue;
                }
                0xF0 => {
                    self.sysex = Some(vec![status]);
                    continue;
                }
                0xF7 => {
                    if let Some(mut sysex) = self.sysex.take() {
                        sysex.push(status);
                        out(&sysex);
                    }
                    continue;
                }
                0xF1 | 0xF3 | 0xC0..=0xDF => 1,
                0xF2 | 0x80..=0xBF | 0xE0..=0xEF => 2,
                _ => 0,
            };
            self.sysex = None;
            if status < 0xF0 {
                running = Some(status);
            }
            let Some((data, after)) = rest.split_at_checked(length) else {
                return;
            };
            if data.iter().any(|b| b & 0x80 != 0) {
                return;
            }
            let mut message = [status, 0, 0];
            message[1..=length].copy_from_slice(data);
            out(&message[..=length]);
            rest = after;
        }
    }
}

/// One MIDI message as Bluetooth packets of at most `max` bytes. Only SysEx needs more
/// than one.
fn packets(message: &[u8], millis: u64, max: usize) -> Vec<Vec<u8>> {
    // 13 bits of milliseconds: the high 6 in the header, the low 7 before each status.
    let header = 0x80 | (millis >> 7 & 0x3F) as u8;
    let timestamp = 0x80 | (millis & 0x7F) as u8;
    let mut done = Vec::new();
    let mut packet = vec![header, timestamp];
    for &byte in message {
        // The end of a SysEx has a timestamp of its own.
        let end = byte == 0xF7;
        if packet.len() + 1 + usize::from(end) > max {
            done.push(std::mem::replace(&mut packet, vec![header]));
        }
        if end {
            packet.push(timestamp);
        }
        packet.push(byte);
    }
    done.push(packet);
    done
}

#[cfg(test)]
mod tests;
