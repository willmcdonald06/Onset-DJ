// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bluetooth LE MIDI on Linux, through BlueZ on the system D-Bus. Not RT-safe.
//!
//! macOS and iOS make a connected Bluetooth controller an ordinary MIDI port. BlueZ only
//! does with its optional MIDI plugin, which Fedora among others leaves out. So the app
//! talks to the controller's MIDI characteristic itself. Where BlueZ has the plugin, it
//! keeps that characteristic to itself and the controller is an ALSA port as usual.

use std::collections::HashMap;
use std::io::Read;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use zbus::message::Flags;
use zbus::{Connection, Message, OwnedObjectPath, OwnedVariant, Variant, block_on};

use crate::BluetoothSearch;

const MIDI_SERVICE: &str = "03b80e5a-ede8-4b33-a751-6ce34ec4c700";
const MIDI_IO: &str = "7772e5db-3868-4112-a1a9-f2669d106bf3";

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// What port names end in, as on macOS.
const SUFFIX: &str = " Bluetooth";

/// Longest wait for BlueZ on the control thread. Opening a controller can include
/// pairing.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Connecting takes BlueZ up to 40 seconds to give up on.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
const SEARCH_TIME: Duration = Duration::from_secs(30);
/// How often to look for a known controller that has been switched on again.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(10);

/// The smallest packet every controller takes.
const MIN_PACKET: usize = 20;
/// Longer SysEx than any controller sends: drop it rather than grow forever.
const MAX_SYSEX: usize = 64 * 1024;

type Options = HashMap<&'static str, Variant<'static>>;
type Interfaces = HashMap<String, HashMap<String, OwnedVariant>>;

/// The system bus as the control thread uses it, made when first needed.
static SYSTEM: Mutex<Option<Bluez>> = Mutex::new(None);
static SEARCHING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Device {
    path: OwnedObjectPath,
    name: String,
    connected: bool,
    /// The user connected it here before, so it may be connected again unasked.
    trusted: bool,
    /// Heard in the current search.
    nearby: bool,
    /// Where to read and write MIDI, once connected.
    midi_io: Option<OwnedObjectPath>,
}

/// BlueZ's adapters that are on, and the devices that have MIDI.
#[derive(Debug, Default)]
struct Found {
    adapters: Vec<OwnedObjectPath>,
    devices: Vec<Device>,
}

#[derive(Clone)]
struct Bluez {
    bus: Connection,
}

impl Bluez {
    fn system(timeout: Duration) -> zbus::Result<Self> {
        let builder = zbus::connection::Builder::system().method_timeout(timeout);
        let bus = block_on(builder.build())?;
        Ok(Self { bus })
    }

    /// The shared connection for short calls, or `None` without a system bus.
    fn shared() -> Option<Self> {
        let mut shared = SYSTEM.lock().unwrap_or_else(PoisonError::into_inner);
        if shared.as_ref().is_none_or(|b| b.bus.is_closed()) {
            *shared = match Self::system(CALL_TIMEOUT) {
                Ok(bluez) => Some(bluez),
                Err(err) => {
                    tracing::debug!("no system D-Bus, so no Bluetooth controllers: {err}");
                    None
                }
            };
        }
        shared.clone()
    }

    fn call<B>(&self, path: &str, interface: &str, method: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::wire::DynamicType,
    {
        let call = self
            .bus
            .call_method(Some(BLUEZ), path, Some(interface), method, body);
        block_on(call)
    }

    fn look(&self) -> zbus::Result<Found> {
        let reply = self.call(
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            &(),
        )?;
        let objects: HashMap<OwnedObjectPath, Interfaces> = reply.body().deserialize()?;
        Ok(Found::from_objects(&objects))
    }

    fn connect(&self, device: &Device) -> zbus::Result<()> {
        self.call(&device.path, DEVICE, "Connect", &())?;
        Ok(())
    }

    /// Have BlueZ remember the device, and this app connect it again next time.
    fn trust(&self, device: &Device) -> zbus::Result<()> {
        let body = (DEVICE, "Trusted", Variant::from(true));
        self.call(&device.path, PROPERTIES, "Set", &body)?;
        Ok(())
    }

    fn start_discovery(&self, adapters: &[OwnedObjectPath]) -> zbus::Result<()> {
        for adapter in adapters {
            let filter = Options::from([
                ("UUIDs", Variant::from(vec![MIDI_SERVICE])),
                ("Transport", Variant::from("le")),
            ]);
            self.call(adapter, ADAPTER, "SetDiscoveryFilter", &(filter,))?;
            self.call(adapter, ADAPTER, "StartDiscovery", &())?;
        }
        Ok(())
    }

    fn stop_discovery(&self, adapters: &[OwnedObjectPath]) {
        for adapter in adapters {
            if let Err(err) = self.call(adapter, ADAPTER, "StopDiscovery", &()) {
                tracing::debug!("can't stop the Bluetooth search: {err}");
            }
        }
    }

    /// Look for a controller for up to `time` and connect the first one found.
    fn search(&self, time: Duration) -> zbus::Result<BluetoothSearch> {
        let deadline = Instant::now() + time;
        let mut searching = false;
        let mut problem = None;
        let mut result = None;
        let mut adapters = Vec::new();
        while result.is_none() && Instant::now() < deadline {
            let found = self.look()?;
            if found.adapters.is_empty() {
                return Ok(BluetoothSearch::Off);
            }
            adapters = found.adapters;
            if let Some(ready) = found.devices.iter().find(|d| d.midi_io.is_some()) {
                if let Err(err) = self.trust(ready) {
                    tracing::warn!("{} won't reconnect by itself: {err}", ready.name);
                }
                result = Some(BluetoothSearch::Connected(ready.name.clone()));
                break;
            }
            match found.devices.iter().find(|d| d.nearby && !d.connected) {
                Some(device) => {
                    // Many adapters can't search and connect at once.
                    if searching {
                        self.stop_discovery(&adapters);
                        searching = false;
                    }
                    tracing::info!("connecting to {} over Bluetooth", device.name);
                    match self.connect(device) {
                        Ok(()) => problem = None,
                        Err(err) => {
                            tracing::warn!("can't connect to {}: {err}", device.name);
                            problem = Some(format!("{}: {err}", device.name));
                        }
                    }
                }
                // Connected, but BlueZ is still asking it what it has.
                None if found.devices.iter().any(|d| d.connected) => {}
                None if !searching => {
                    self.start_discovery(&adapters)?;
                    searching = true;
                }
                None => {}
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        if searching {
            self.stop_discovery(&adapters);
        }
        Ok(match (result, problem) {
            (Some(result), _) => result,
            (None, Some(problem)) => BluetoothSearch::Failed(problem),
            (None, None) => BluetoothSearch::NotFound,
        })
    }

    /// Connect controllers used before that are back.
    fn reconnect(&self) -> zbus::Result<()> {
        let found = self.look()?;
        if found.adapters.is_empty() {
            return Ok(());
        }
        for device in found.devices.iter().filter(|d| d.trusted && !d.connected) {
            match self.connect(device) {
                Ok(()) => tracing::info!("{} is back over Bluetooth", device.name),
                Err(err) => tracing::debug!("{} isn't there: {err}", device.name),
            }
        }
        Ok(())
    }

    fn open<F>(&self, midi_io: &OwnedObjectPath, mut on_message: F) -> zbus::Result<BlePort>
    where
        F: FnMut(u64, &[u8]) + Send + 'static,
    {
        // The standard has the host read it once first; some controllers wait for that.
        if let Err(err) = self.call(midi_io, CHARACTERISTIC, "ReadValue", &(Options::default(),)) {
            tracing::debug!("reading the MIDI characteristic failed: {err}");
        }
        let reply = self.call(
            midi_io,
            CHARACTERISTIC,
            "AcquireNotify",
            &(Options::default(),),
        )?;
        let (fd, mtu): (zbus::OwnedFd, u16) = reply.body().deserialize()?;
        // A packet socket, one packet per read; `UnixStream` reads and shuts it down.
        let socket = UnixStream::from(std::os::fd::OwnedFd::from(fd));
        socket.set_nonblocking(false)?;
        let mut reader = socket.try_clone()?;
        let started = Instant::now();
        let thread = std::thread::Builder::new()
            .name("bluetooth-midi".into())
            .spawn(move || {
                let mut decoder = Decoder::default();
                let mut packet = [0; 1024];
                loop {
                    match reader.read(&mut packet) {
                        Ok(0) => break,
                        Ok(n) => {
                            let now = started.elapsed().as_micros() as u64;
                            decoder.decode(&packet[..n], &mut |bytes| on_message(now, bytes));
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(err) => {
                            tracing::debug!("Bluetooth MIDI input ended: {err}");
                            break;
                        }
                    }
                }
            })?;
        Ok(BlePort {
            bluez: self.clone(),
            midi_io: midi_io.clone(),
            // Three bytes of each packet are Bluetooth's.
            max_packet: usize::from(mtu).saturating_sub(3).max(MIN_PACKET),
            started,
            socket,
            thread: Some(thread),
        })
    }
}

impl Found {
    fn from_objects(objects: &HashMap<OwnedObjectPath, Interfaces>) -> Self {
        let mut found = Self::default();
        for (path, interfaces) in objects {
            if let Some(adapter) = interfaces.get(ADAPTER) {
                if flag(adapter, "Powered") {
                    found.adapters.push(path.clone());
                }
            }
            let Some(device) = interfaces.get(DEVICE) else {
                continue;
            };
            let has_midi = device
                .get("UUIDs")
                .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
                .is_some_and(|uuids| uuids.iter().any(|u| u.eq_ignore_ascii_case(MIDI_SERVICE)));
            if !has_midi {
                continue;
            }
            let connected = flag(device, "Connected");
            let ready = connected && flag(device, "ServicesResolved");
            found.devices.push(Device {
                path: path.clone(),
                name: text(device, "Alias")
                    .unwrap_or("MIDI controller")
                    .to_string(),
                connected,
                trusted: flag(device, "Trusted"),
                nearby: device.contains_key("RSSI"),
                midi_io: match ready {
                    true => midi_io_of(path, objects),
                    false => None,
                },
            });
        }
        found.devices.sort_by(|a, b| a.path.cmp(&b.path));
        found
    }
}

/// The MIDI characteristic among the objects below `device`.
fn midi_io_of(
    device: &OwnedObjectPath,
    objects: &HashMap<OwnedObjectPath, Interfaces>,
) -> Option<OwnedObjectPath> {
    let below = format!("{}/", device.as_str());
    objects
        .iter()
        .filter(|(path, _)| path.as_str().starts_with(&below))
        .find(|(_, interfaces)| {
            interfaces
                .get(CHARACTERISTIC)
                .and_then(|c| text(c, "UUID"))
                .is_some_and(|uuid| uuid.eq_ignore_ascii_case(MIDI_IO))
        })
        .map(|(path, _)| path.clone())
}

fn flag(properties: &HashMap<String, OwnedVariant>, name: &str) -> bool {
    properties
        .get(name)
        .is_some_and(|v| v.downcast_ref::<bool>().unwrap_or(false))
}

fn text<'a>(properties: &'a HashMap<String, OwnedVariant>, name: &str) -> Option<&'a str> {
    properties.get(name)?.downcast_ref::<&str>().ok()
}

fn port_name(device: &Device) -> String {
    format!("{}{SUFFIX}", device.name)
}

/// The connected controllers' port names. Empty without Bluetooth.
pub(crate) fn port_names() -> Vec<String> {
    let Some(bluez) = Bluez::shared() else {
        return Vec::new();
    };
    match bluez.look() {
        Ok(found) => found
            .devices
            .iter()
            .filter(|d| d.midi_io.is_some())
            .map(port_name)
            .collect(),
        Err(err) => {
            tracing::debug!("can't ask BlueZ for controllers: {err}");
            Vec::new()
        }
    }
}

/// Open the controller called `name` by [`port_names`]; `None` if there is none.
pub(crate) fn open<F>(name: &str, on_message: F) -> Option<Result<BlePort, String>>
where
    F: FnMut(u64, &[u8]) + Send + 'static,
{
    let bluez = Bluez::shared()?;
    let devices = bluez.look().ok()?.devices;
    let device = devices.iter().find(|d| port_name(d) == name)?;
    let midi_io = device.midi_io.as_ref()?;
    Some(bluez.open(midi_io, on_message).map_err(|e| e.to_string()))
}

/// Whether `name` could be one of [`port_names`].
pub(crate) fn is_port_name(name: &str) -> bool {
    name.ends_with(SUFFIX)
}

/// Look for a controller and connect it, on a thread of its own. `done` gets the result;
/// it isn't called if a search is already running.
pub(crate) fn search(done: impl FnOnce(BluetoothSearch) + Send + 'static) {
    if SEARCHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("bluetooth-search".into())
        .spawn(move || {
            let result = Bluez::system(CONNECT_TIMEOUT).and_then(|b| b.search(SEARCH_TIME));
            SEARCHING.store(false, Ordering::Release);
            done(result.unwrap_or_else(|err| {
                tracing::warn!("the Bluetooth search failed: {err}");
                BluetoothSearch::Failed(err.to_string())
            }));
        });
    if let Err(err) = spawned {
        SEARCHING.store(false, Ordering::Release);
        tracing::warn!("can't start the Bluetooth search: {err}");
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
                let mut bluez = None;
                while !stopped.load(Ordering::Acquire) {
                    if !SEARCHING.load(Ordering::Acquire) {
                        let known = bluez
                            .take()
                            .map_or_else(|| Bluez::system(CONNECT_TIMEOUT), Ok);
                        bluez = match known.and_then(|b| b.reconnect().map(|()| b)) {
                            Ok(connected) => Some(connected),
                            Err(err) => {
                                tracing::debug!("can't look for Bluetooth controllers: {err}");
                                None
                            }
                        };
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

/// An open controller. Dropping it stops listening; the controller stays connected.
pub(crate) struct BlePort {
    bluez: Bluez,
    midi_io: OwnedObjectPath,
    max_packet: usize,
    started: Instant,
    socket: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl BlePort {
    pub(crate) fn send(&self, bytes: &[u8]) -> zbus::Result<()> {
        let millis = self.started.elapsed().as_millis() as u64;
        for packet in packets(bytes, millis, self.max_packet) {
            let options = Options::from([("type", Variant::from("command"))]);
            // Nobody waits for the reply: that would hold up the control thread.
            let message = Message::method_call(self.midi_io.as_str(), "WriteValue")
                .destination(BLUEZ)
                .interface(CHARACTERISTIC)
                .with_flags(Flags::NO_REPLY_EXPECTED)
                .build(&(packet, options))?;
            block_on(self.bluez.bus.send(&message))?;
        }
        Ok(())
    }
}

impl Drop for BlePort {
    fn drop(&mut self) {
        // Ends the thread's read, and tells BlueZ to stop the notifications.
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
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
