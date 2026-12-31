// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bluetooth controllers through Windows' own Bluetooth API.
//!
//! The classic MIDI API that `midir` uses never shows them, paired or not. So this talks
//! to the controller's MIDI characteristic itself, without pairing. Windows doesn't
//! remember unpaired devices: the ones to reconnect are kept in a file.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEAdvertisementWatcherStatus, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattDeviceService, GattSession, GattValueChangedEventArgs,
    GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothAdapter, BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Devices::Radios::RadioState;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter};
use windows::core::GUID;

use super::{Decoder, MIN_PACKET, NAMELESS, NO_ANSWER, Seen, packets, port_name};

const MIDI_SERVICE: GUID = GUID::from_u128(0x03b80e5a_ede8_4b33_a751_6ce34ec4c700);
const MIDI_IO: GUID = GUID::from_u128(0x7772e5db_3868_4112_a1a9_f2669d106bf3);

/// An advertisement older than this doesn't count as nearby.
const FRESH: Duration = Duration::from_secs(3);

/// The connected controllers. Windows keeps a connection only as long as it's held.
static LINKS: Mutex<Vec<Link>> = Mutex::new(Vec::new());
static REMEMBERED: Mutex<Remembered> = Mutex::new(Remembered {
    file: None,
    list: ControllerFile {
        controllers: Vec::new(),
    },
});

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Controller {
    /// Its Bluetooth address, in hexadecimal.
    address: String,
    name: String,
}

#[derive(Default, Serialize, Deserialize)]
struct ControllerFile {
    #[serde(default)]
    controllers: Vec<Controller>,
}

struct Remembered {
    file: Option<PathBuf>,
    list: ControllerFile,
}

impl Remembered {
    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        if let Some(folder) = file.parent() {
            // If this fails, so does the writing.
            let _ = std::fs::create_dir_all(folder);
        }
        let written = toml::to_string(&self.list)
            .map_err(|e| e.to_string())
            .and_then(|text| std::fs::write(file, text).map_err(|e| e.to_string()));
        if let Err(err) = written {
            tracing::warn!("can't save the Bluetooth controllers: {err}");
        }
    }
}

/// Keep the controllers to reconnect in `file`.
pub(crate) fn remember_in(file: Option<PathBuf>) {
    let list = file
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|text| match toml::from_str(&text) {
            Ok(list) => Some(list),
            Err(err) => {
                tracing::warn!("can't read the Bluetooth controllers: {err}");
                None
            }
        })
        .unwrap_or_default();
    *lock(&REMEMBERED) = Remembered { file, list };
}

fn id_of(address: u64) -> String {
    format!("{address:012x}")
}

fn address_of(id: &str) -> Option<u64> {
    u64::from_str_radix(id, 16).ok()
}

/// A held connection.
#[derive(Clone)]
struct Link {
    address: u64,
    name: String,
    device: BluetoothLEDevice,
    session: GattSession,
    service: GattDeviceService,
    midi_io: GattCharacteristic,
}

impl Link {
    fn make(address: u64, name: &str) -> Result<Self, String> {
        let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
            .and_then(|found| found.join())
            .map_err(|_| NO_ANSWER.to_string())?;
        match Self::on(address, name, &device) {
            Ok(link) => Ok(link),
            Err(err) => {
                let _ = device.Close();
                Err(err)
            }
        }
    }

    fn on(address: u64, name: &str, device: &BluetoothLEDevice) -> Result<Self, String> {
        let text = |e: windows::core::Error| e.to_string();
        let session = device
            .BluetoothDeviceId()
            .and_then(|id| GattSession::FromDeviceIdAsync(&id)?.join())
            .map_err(text)?;
        session.SetMaintainConnection(true).map_err(text)?;

        // Asking for the service is what connects.
        let services = device
            .GetGattServicesForUuidWithCacheModeAsync(MIDI_SERVICE, BluetoothCacheMode::Uncached)
            .and_then(|found| found.join())
            .map_err(text)?;
        check(services.Status().map_err(text)?)?;
        let service = services
            .Services()
            .and_then(|list| list.GetAt(0))
            .map_err(|_| "it has no MIDI".to_string())?;
        let found = service
            .GetCharacteristicsForUuidWithCacheModeAsync(MIDI_IO, BluetoothCacheMode::Uncached)
            .and_then(|found| found.join())
            .map_err(text)?;
        check(found.Status().map_err(text)?)?;
        let midi_io = found
            .Characteristics()
            .and_then(|list| list.GetAt(0))
            .map_err(|_| "it has no MIDI".to_string())?;

        // The standard has the host read it once first; some controllers wait for that.
        if let Err(err) = midi_io.ReadValueAsync().and_then(|read| read.join()) {
            tracing::debug!("reading the MIDI characteristic failed: {err}");
        }
        let notify = GattClientCharacteristicConfigurationDescriptorValue::Notify;
        let status = midi_io
            .WriteClientCharacteristicConfigurationDescriptorAsync(notify)
            .and_then(|written| written.join())
            .map_err(text)?;
        check(status)?;
        Ok(Self {
            address,
            name: name.to_string(),
            device: device.clone(),
            session,
            service,
            midi_io,
        })
    }

    fn is_up(&self) -> bool {
        self.device
            .ConnectionStatus()
            .is_ok_and(|status| status == BluetoothConnectionStatus::Connected)
    }

    /// Windows disconnects once nothing holds the device.
    fn close(&self) {
        let _ = self.session.SetMaintainConnection(false);
        let _ = self.service.Close();
        let _ = self.session.Close();
        let _ = self.device.Close();
    }
}

fn check(status: GattCommunicationStatus) -> Result<(), String> {
    match status {
        GattCommunicationStatus::Success => Ok(()),
        GattCommunicationStatus::Unreachable => Err(NO_ANSWER.to_string()),
        // Windows' own MIDI driver takes a paired one for itself.
        GattCommunicationStatus::AccessDenied => {
            Err("remove it in Windows' Bluetooth settings first".to_string())
        }
        _ => Err("it refused the connection".to_string()),
    }
}

/// The controllers that are connected now; lets go of those that have gone.
fn links() -> Vec<Link> {
    let mut links = lock(&LINKS);
    links.retain(|link| {
        let up = link.is_up();
        if !up {
            link.close();
        }
        up
    });
    links.clone()
}

/// Connect a controller, unless it is already.
fn link(address: u64, name: &str) -> Result<(), String> {
    if links().iter().any(|l| l.address == address) {
        return Ok(());
    }
    let link = Link::make(address, name)?;
    let mut links = lock(&LINKS);
    match links.iter().any(|l| l.address == address) {
        // Connected by the other thread meanwhile. Windows shares the connection.
        true => link.close(),
        false => links.push(link),
    }
    Ok(())
}

/// The connected controllers' port names.
pub(crate) fn port_names() -> Vec<String> {
    links().iter().map(|l| port_name(&l.name)).collect()
}

/// Open the controller called `name` by [`port_names`]; `None` if there is none.
pub(crate) fn open<F>(name: &str, on_message: F) -> Option<Result<BlePort, String>>
where
    F: FnMut(u64, &[u8]) + Send + 'static,
{
    let link = links().into_iter().find(|l| port_name(&l.name) == name)?;
    Some(BlePort::open(&link, on_message).map_err(|e| e.to_string()))
}

/// Connects the controllers in the file.
pub(super) struct Known;

impl Known {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn reconnect(&mut self) {
        let controllers = lock(&REMEMBERED).list.controllers.clone();
        let up = links();
        for controller in controllers {
            let Some(address) = address_of(&controller.address) else {
                continue;
            };
            if up.iter().any(|l| l.address == address) {
                continue;
            }
            match link(address, &controller.name) {
                Ok(()) => tracing::info!("{} is back over Bluetooth", controller.name),
                Err(err) => tracing::debug!("{} isn't there: {err}", controller.name),
            }
        }
    }
}

struct Heard {
    name: String,
    midi: bool,
    at: Instant,
}

/// Searches for controllers while it lives.
pub(super) struct Radio {
    watcher: BluetoothLEAdvertisementWatcher,
    heard: Arc<Mutex<HashMap<u64, Heard>>>,
}

impl Radio {
    pub(super) fn new() -> Result<Self, String> {
        Self::listen().map_err(|e| e.to_string())
    }

    fn listen() -> windows::core::Result<Self> {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        // Asks devices for their names too.
        watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
        let heard = Arc::new(Mutex::new(HashMap::new()));
        let hearing = Arc::clone(&heard);
        // No filter for MIDI: the name often comes in an advertisement of its own.
        watcher.Received(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<'_, BluetoothLEAdvertisementReceivedEventArgs>| {
                hear(&hearing, args.ok()?)
            },
        ))?;
        Ok(Self { watcher, heard })
    }

    /// The controllers around; `None` while Bluetooth is off.
    pub(super) fn look(&mut self) -> Result<Option<Vec<Seen>>, String> {
        let on = BluetoothAdapter::GetDefaultAsync()
            .and_then(|found| found.join())
            .and_then(|adapter| adapter.GetRadioAsync()?.join())
            .and_then(|radio| radio.State())
            .is_ok_and(|state| state == RadioState::On);
        if !on {
            return Ok(None);
        }
        let status = self.watcher.Status().map_err(|e| e.to_string())?;
        if status != BluetoothLEAdvertisementWatcherStatus::Started {
            if let Err(err) = self.watcher.Start() {
                tracing::debug!("can't start a Bluetooth search yet: {err}");
            }
        }
        let links = links();
        let mut seen: Vec<Seen> = links
            .iter()
            .map(|l| Seen {
                id: id_of(l.address),
                name: l.name.clone(),
                nearby: true,
                connected: true,
            })
            .collect();
        for (address, heard) in lock(&self.heard).iter() {
            if heard.midi && !links.iter().any(|l| l.address == *address) {
                seen.push(Seen {
                    id: id_of(*address),
                    name: heard.name.clone(),
                    nearby: heard.at.elapsed() < FRESH,
                    connected: false,
                });
            }
        }
        Ok(Some(seen))
    }

    /// Connect a controller and have it reconnect from now on. Returns its port's name.
    pub(super) fn connect(&mut self, id: &str) -> Result<String, String> {
        let address = address_of(id).ok_or("it has no address")?;
        let name = lock(&self.heard)
            .get(&address)
            .map_or_else(|| NAMELESS.to_string(), |h| h.name.clone());
        link(address, &name)?;
        let mut remembered = lock(&REMEMBERED);
        remembered.list.controllers.retain(|c| c.address != id);
        remembered.list.controllers.push(Controller {
            address: id.to_string(),
            name: name.clone(),
        });
        remembered.save();
        Ok(port_name(&name))
    }

    pub(super) fn disconnect(&mut self, id: &str) -> Result<(), String> {
        {
            let mut remembered = lock(&REMEMBERED);
            remembered.list.controllers.retain(|c| c.address != id);
            remembered.save();
        }
        lock(&LINKS).retain(|link| {
            let keep = id_of(link.address) != id;
            if !keep {
                link.close();
            }
            keep
        });
        Ok(())
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
    }
}

/// Take down who sent an advertisement.
fn hear(
    heard: &Mutex<HashMap<u64, Heard>>,
    args: &BluetoothLEAdvertisementReceivedEventArgs,
) -> windows::core::Result<()> {
    let advertisement = args.Advertisement()?;
    let name = advertisement.LocalName()?.to_string();
    let midi = advertisement
        .ServiceUuids()?
        .into_iter()
        .any(|uuid| uuid == MIDI_SERVICE);
    let mut heard = lock(heard);
    let device = heard.entry(args.BluetoothAddress()?).or_insert(Heard {
        name: NAMELESS.to_string(),
        midi: false,
        at: Instant::now(),
    });
    device.midi |= midi;
    device.at = Instant::now();
    if !name.is_empty() {
        device.name = name;
    }
    Ok(())
}

/// An open controller. Dropping it stops listening; the controller stays connected.
pub(crate) struct BlePort {
    midi_io: GattCharacteristic,
    listening: i64,
    max_packet: usize,
    started: Instant,
}

impl BlePort {
    fn open<F>(link: &Link, on_message: F) -> windows::core::Result<Self>
    where
        F: FnMut(u64, &[u8]) + Send + 'static,
    {
        let started = Instant::now();
        let state = Mutex::new((Decoder::default(), on_message));
        let listening = link.midi_io.ValueChanged(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<'_, GattValueChangedEventArgs>| {
                let reader = DataReader::FromBuffer(&args.ok()?.CharacteristicValue()?)?;
                let mut packet = vec![0; reader.UnconsumedBufferLength()? as usize];
                reader.ReadBytes(&mut packet)?;
                let now = started.elapsed().as_micros() as u64;
                let mut state = lock(&state);
                let (decoder, on_message) = &mut *state;
                decoder.decode(&packet, &mut |bytes| on_message(now, bytes));
                Ok(())
            },
        ))?;
        // Three bytes of each packet are Bluetooth's.
        let max_packet = usize::from(link.session.MaxPduSize()?).saturating_sub(3);
        Ok(Self {
            midi_io: link.midi_io.clone(),
            listening,
            max_packet: max_packet.max(MIN_PACKET),
            started,
        })
    }

    pub(crate) fn send(&self, bytes: &[u8]) -> windows::core::Result<()> {
        let millis = self.started.elapsed().as_millis() as u64;
        for packet in packets(bytes, millis, self.max_packet) {
            let writer = DataWriter::new()?;
            writer.WriteBytes(&packet)?;
            // Not waited for: that would hold up the control thread.
            self.midi_io.WriteValueWithOptionAsync(
                &writer.DetachBuffer()?,
                GattWriteOption::WriteWithoutResponse,
            )?;
        }
        Ok(())
    }
}

impl Drop for BlePort {
    fn drop(&mut self) {
        let _ = self.midi_io.RemoveValueChanged(self.listening);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_are_remembered_by_address() {
        let address = 0x1869_0A00_A2F2;
        assert_eq!(id_of(address), "18690a00a2f2");
        assert_eq!(address_of(&id_of(address)), Some(address));
        let file = ControllerFile {
            controllers: vec![Controller {
                address: id_of(address),
                name: "DJControl Mix Ultra".into(),
            }],
        };
        let text = toml::to_string(&file).unwrap();
        let read: ControllerFile = toml::from_str(&text).unwrap();
        assert_eq!(read.controllers, file.controllers);
    }
}
