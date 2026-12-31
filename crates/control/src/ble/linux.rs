// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bluetooth controllers through BlueZ, on the system D-Bus.
//!
//! BlueZ makes them ALSA ports with its optional MIDI plugin, which Fedora among others
//! leaves out. So this talks to the controller's MIDI characteristic itself. Where BlueZ
//! has the plugin, it keeps that characteristic to itself and the controller is an ALSA
//! port as usual.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use zbus::message::Flags;
use zbus::{Connection, Message, OwnedObjectPath, OwnedVariant, Variant, block_on};

use super::{Decoder, MIN_PACKET, NAMELESS, NO_ANSWER, Seen, packets, port_name};

const MIDI_SERVICE: &str = "03b80e5a-ede8-4b33-a751-6ce34ec4c700";
const MIDI_IO: &str = "7772e5db-3868-4112-a1a9-f2669d106bf3";

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Longest wait for BlueZ on the control thread. Opening a controller can include
/// pairing.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Connecting takes BlueZ up to 40 seconds to give up on.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest wait for a connected controller to say what it has.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);

type Options = HashMap<&'static str, Variant<'static>>;
type Interfaces = HashMap<String, HashMap<String, OwnedVariant>>;

/// The system bus as the control thread uses it, made when first needed.
static SYSTEM: Mutex<Option<Bluez>> = Mutex::new(None);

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

    fn connect(&self, device: &str) -> zbus::Result<()> {
        self.call(device, DEVICE, "Connect", &())?;
        Ok(())
    }

    /// Whether BlueZ is to remember the device, and this app to connect it again by itself.
    fn trust(&self, device: &str, trusted: bool) -> zbus::Result<()> {
        let body = (DEVICE, "Trusted", Variant::from(trusted));
        self.call(device, PROPERTIES, "Set", &body)?;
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

    /// Connect controllers used before that are back.
    fn reconnect(&self) -> zbus::Result<()> {
        let found = self.look()?;
        if found.adapters.is_empty() {
            return Ok(());
        }
        for device in found.devices.iter().filter(|d| d.trusted && !d.connected) {
            match self.connect(&device.path) {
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
                name: text(device, "Alias").unwrap_or(NAMELESS).to_string(),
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
            .map(|d| port_name(&d.name))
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
    let device = devices.iter().find(|d| port_name(&d.name) == name)?;
    let midi_io = device.midi_io.as_ref()?;
    Some(bluez.open(midi_io, on_message).map_err(|e| e.to_string()))
}

/// BlueZ remembers which devices are trusted by itself.
pub(crate) fn remember_in(_file: Option<PathBuf>) {}

/// Connects the controllers BlueZ was told to trust.
pub(super) struct Known {
    bluez: Option<Bluez>,
}

impl Known {
    pub(super) fn new() -> Self {
        Self { bluez: None }
    }

    pub(super) fn reconnect(&mut self) {
        let bluez = match self.bluez.take() {
            Some(bluez) => Ok(bluez),
            None => Bluez::system(CONNECT_TIMEOUT),
        };
        match bluez.and_then(|b| b.reconnect().map(|()| b)) {
            Ok(bluez) => self.bluez = Some(bluez),
            Err(err) => tracing::debug!("can't look for Bluetooth controllers: {err}"),
        }
    }
}

/// Searches for controllers while it lives.
pub(super) struct Radio {
    bluez: Bluez,
    /// Where a search is running.
    searching: Vec<OwnedObjectPath>,
    /// Trusted devices are known to BlueZ even when they are off: list those heard.
    heard: HashSet<OwnedObjectPath>,
}

impl Radio {
    pub(super) fn new() -> Result<Self, String> {
        let bluez = Bluez::system(CONNECT_TIMEOUT).map_err(|e| e.to_string())?;
        Ok(Self::on(bluez))
    }

    fn on(bluez: Bluez) -> Self {
        Self {
            bluez,
            searching: Vec::new(),
            heard: HashSet::new(),
        }
    }

    /// The controllers around; `None` while Bluetooth is off.
    pub(super) fn look(&mut self) -> Result<Option<Vec<Seen>>, String> {
        let found = self.bluez.look().map_err(|e| e.to_string())?;
        if found.adapters.is_empty() {
            self.searching.clear();
            return Ok(None);
        }
        if self.searching != found.adapters {
            self.stop();
            match self.bluez.start_discovery(&found.adapters) {
                Ok(()) => self.searching = found.adapters,
                // Just switched on, or busy connecting: the next look tries again.
                Err(err) => tracing::debug!("can't start a Bluetooth search yet: {err}"),
            }
        }
        let mut seen = Vec::new();
        for device in found.devices {
            if device.nearby || device.connected {
                self.heard.insert(device.path.clone());
            }
            if self.heard.contains(&device.path) {
                seen.push(Seen {
                    id: device.path.to_string(),
                    name: device.name,
                    nearby: device.nearby,
                    connected: device.connected,
                });
            }
        }
        Ok(Some(seen))
    }

    /// Connect a controller and have it reconnect from now on. Returns its port's name.
    pub(super) fn connect(&mut self, id: &str) -> Result<String, String> {
        // Many adapters can't search and connect at once.
        self.stop();
        let mut tries = 0;
        while let Err(err) = self.bluez.connect(id) {
            tries += 1;
            tracing::debug!("connecting to {id}, try {tries}: {err}");
            let text = err.to_string();
            // An attempt to reconnect it may be running; it gets there or gives up.
            let busy = text.contains("InProgress") || text.contains("in progress");
            match (busy, tries) {
                (true, ..40) | (false, ..2) => std::thread::sleep(Duration::from_secs(1)),
                _ if text.contains("abort") || text.contains("imeout") => {
                    return Err(NO_ANSWER.to_string());
                }
                _ => return Err(text),
            }
        }
        let deadline = Instant::now() + RESOLVE_TIMEOUT;
        loop {
            let found = self.bluez.look().map_err(|e| e.to_string())?;
            let device = found.devices.iter().find(|d| d.path.as_str() == id);
            if let Some(device) = device.filter(|d| d.midi_io.is_some()) {
                if let Err(err) = self.bluez.trust(id, true) {
                    tracing::warn!("{} won't reconnect by itself: {err}", device.name);
                }
                return Ok(port_name(&device.name));
            }
            if Instant::now() > deadline {
                return Err("it connected, but offered no MIDI".to_string());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub(super) fn disconnect(&mut self, id: &str) -> Result<(), String> {
        let gone = self.bluez.trust(id, false).and_then(|()| {
            self.bluez.call(id, DEVICE, "Disconnect", &())?;
            Ok(())
        });
        gone.map_err(|e| e.to_string())
    }

    fn stop(&mut self) {
        self.bluez.stop_discovery(&self.searching);
        self.searching.clear();
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        self.stop();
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

#[cfg(test)]
mod tests;
