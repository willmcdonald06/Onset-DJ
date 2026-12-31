// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::{Arc, mpsc};

use zbus::ObjectPath;

use super::super::{Command, is_port_name, pick};
use super::*;
use crate::{BluetoothNews, BluetoothState};

const ADAPTER_PATH: &str = "/org/bluez/hci0";
const DEVICE_PATH: &str = "/org/bluez/hci0/dev_00_11_22_33_44_55";
const MIDI_IO_PATH: &str = "/org/bluez/hci0/dev_00_11_22_33_44_55/service0010/char0011";

#[derive(Default)]
struct State {
    powered: bool,
    /// Whether the controller is on, for a search to find.
    present: bool,
    discovering: bool,
    connected: bool,
    trusted: bool,
    refuse: bool,
    controller: Option<UnixStream>,
}

type Shared = Arc<Mutex<State>>;

struct Objects(Shared);

#[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
impl Objects {
    fn get_managed_objects(&self) -> HashMap<OwnedObjectPath, Interfaces> {
        fn owned<'a>(value: impl Into<Variant<'a>>) -> OwnedVariant {
            value.into().try_to_owned().unwrap()
        }
        fn at(path: &str) -> OwnedObjectPath {
            ObjectPath::try_from(path).unwrap().into()
        }
        let state = self.0.lock().unwrap();
        let mut objects = HashMap::from([(
            at(ADAPTER_PATH),
            HashMap::from([(
                ADAPTER.to_string(),
                HashMap::from([("Powered".to_string(), owned(state.powered))]),
            )]),
        )]);
        let nearby = state.discovering && state.present;
        if nearby || state.connected || state.trusted {
            let mut device = HashMap::from([
                ("Alias".to_string(), owned("DJControl Mix Ultra")),
                ("UUIDs".to_string(), owned(vec![MIDI_SERVICE])),
                ("Connected".to_string(), owned(state.connected)),
                ("ServicesResolved".to_string(), owned(state.connected)),
                ("Trusted".to_string(), owned(state.trusted)),
            ]);
            if nearby {
                device.insert("RSSI".to_string(), owned(-50i16));
            }
            objects.insert(
                at(DEVICE_PATH),
                HashMap::from([(DEVICE.to_string(), device)]),
            );
        }
        if state.connected {
            objects.insert(
                at(MIDI_IO_PATH),
                HashMap::from([(
                    CHARACTERISTIC.to_string(),
                    HashMap::from([("UUID".to_string(), owned(MIDI_IO))]),
                )]),
            );
        }
        objects
    }
}

struct FakeAdapter(Shared);

#[zbus::interface(name = "org.bluez.Adapter1")]
impl FakeAdapter {
    fn set_discovery_filter(&self, filter: HashMap<String, OwnedVariant>) {
        assert!(filter.contains_key("UUIDs"));
    }

    fn start_discovery(&self) {
        self.0.lock().unwrap().discovering = true;
    }

    fn stop_discovery(&self) {
        self.0.lock().unwrap().discovering = false;
    }
}

struct FakeDevice(Shared);

#[zbus::interface(name = "org.bluez.Device1")]
impl FakeDevice {
    fn connect(&self) -> zbus::fdo::Result<()> {
        let mut state = self.0.lock().unwrap();
        if !state.present || state.refuse {
            return Err(zbus::fdo::Error::Failed("refused".into()));
        }
        state.connected = true;
        Ok(())
    }

    fn disconnect(&self) {
        self.0.lock().unwrap().connected = false;
    }

    #[zbus(property)]
    fn trusted(&self) -> bool {
        self.0.lock().unwrap().trusted
    }

    #[zbus(property)]
    fn set_trusted(&self, trusted: bool) {
        self.0.lock().unwrap().trusted = trusted;
    }
}

struct FakeMidi {
    state: Shared,
    written: mpsc::Sender<Vec<u8>>,
}

#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl FakeMidi {
    fn read_value(&self, _options: HashMap<String, OwnedVariant>) -> Vec<u8> {
        Vec::new()
    }

    fn acquire_notify(&self, _options: HashMap<String, OwnedVariant>) -> (zbus::OwnedFd, u16) {
        let (app, controller) = UnixStream::pair().unwrap();
        // BlueZ's sockets don't block.
        app.set_nonblocking(true).unwrap();
        self.state.lock().unwrap().controller = Some(controller);
        (std::os::fd::OwnedFd::from(app).into(), 23)
    }

    fn write_value(&self, value: Vec<u8>, options: HashMap<String, OwnedVariant>) {
        assert_eq!(text(&options, "type"), Some("command"));
        self.written.send(value).unwrap();
    }
}

struct Fake {
    bluez: Bluez,
    state: Shared,
    written: mpsc::Receiver<Vec<u8>>,
    _server: Connection,
}

/// A BlueZ with one controller, at the other end of a socket.
fn fake(state: State) -> Fake {
    let state = Arc::new(Mutex::new(state));
    let (sender, written) = mpsc::channel();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let served = Arc::clone(&state);
    let server = std::thread::spawn(move || {
        let midi = FakeMidi {
            state: Arc::clone(&served),
            written: sender,
        };
        let server = zbus::connection::Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .serve_at("/", Objects(Arc::clone(&served)))
            .serve_at(ADAPTER_PATH, FakeAdapter(Arc::clone(&served)))
            .serve_at(DEVICE_PATH, FakeDevice(served))
            .serve_at(MIDI_IO_PATH, midi);
        block_on(server.build()).unwrap()
    });
    let client = zbus::connection::Builder::unix_stream(ours)
        .p2p()
        .method_timeout(Duration::from_secs(5));
    let bus = block_on(client.build()).unwrap();
    Fake {
        bluez: Bluez { bus },
        state,
        written,
        _server: server.join().unwrap(),
    }
}

/// The picker's thread on a fake BlueZ: what to tell it, and what it says.
fn picking(bluez: Bluez) -> (mpsc::Sender<Command>, mpsc::Receiver<BluetoothNews>) {
    let (commands, inbox) = mpsc::channel();
    let (to_test, news) = mpsc::channel();
    std::thread::spawn(move || {
        pick(Radio::on(bluez), &inbox, &|n| {
            let _ = to_test.send(n);
        })
    });
    (commands, news)
}

fn wait_for(news: &mpsc::Receiver<BluetoothNews>, want: impl Fn(&BluetoothNews) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut others = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match news.recv_timeout(left) {
            Ok(n) if want(&n) => return,
            Ok(n) => others.push(n),
            Err(_) => panic!("only got {others:?}"),
        }
    }
}

fn is_listed(news: &BluetoothNews, state: BluetoothState) -> bool {
    matches!(news, BluetoothNews::Devices(list) if list.len() == 1 && list[0].state == state)
}

#[test]
fn a_controller_is_listed_connected_and_disconnected() {
    let fake = fake(State {
        powered: true,
        ..State::default()
    });
    let (commands, news) = picking(fake.bluez.clone());
    wait_for(&news, |n| *n == BluetoothNews::Devices(Vec::new()));
    fake.state.lock().unwrap().present = true;
    // Found, but only the user's choice connects it.
    wait_for(&news, |n| is_listed(n, BluetoothState::Nearby));
    assert!(!fake.state.lock().unwrap().connected);

    commands.send(Command::Connect(DEVICE_PATH.into())).unwrap();
    wait_for(&news, |n| is_listed(n, BluetoothState::Connecting));
    let connected = BluetoothNews::Connected {
        name: "DJControl Mix Ultra".into(),
        port: "DJControl Mix Ultra Bluetooth".into(),
    };
    wait_for(&news, |n| *n == connected);
    assert!(fake.state.lock().unwrap().trusted);

    commands
        .send(Command::Disconnect(DEVICE_PATH.into()))
        .unwrap();
    wait_for(&news, |n| is_listed(n, BluetoothState::Nearby));
    let deadline = Instant::now() + Duration::from_secs(5);
    drop(commands);
    // Forgotten, and the search ends with the list.
    loop {
        let state = fake.state.lock().unwrap();
        if !state.discovering {
            assert!(!state.trusted && !state.connected);
            break;
        }
        drop(state);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_list_says_when_bluetooth_is_off_or_a_controller_refuses() {
    let fake = fake(State {
        present: true,
        refuse: true,
        ..State::default()
    });
    let (commands, news) = picking(fake.bluez.clone());
    wait_for(&news, |n| *n == BluetoothNews::Off);
    fake.state.lock().unwrap().powered = true;
    wait_for(&news, |n| is_listed(n, BluetoothState::Nearby));
    commands.send(Command::Connect(DEVICE_PATH.into())).unwrap();
    wait_for(
        &news,
        |n| matches!(n, BluetoothNews::Failed(why) if why.contains("refused")),
    );
    wait_for(&news, |n| is_listed(n, BluetoothState::Nearby));
}

#[test]
fn talks_to_a_connected_controller() {
    use std::io::Write;

    let fake = fake(State {
        powered: true,
        present: true,
        connected: true,
        ..State::default()
    });
    let devices = fake.bluez.look().unwrap().devices;
    let name = port_name(&devices[0].name);
    assert!(is_port_name(&name));
    // The name its mapping goes by.
    assert!(crate::preset::Preset::for_port(&name).is_some());

    let (sender, received) = mpsc::channel();
    let port = fake
        .bluez
        .open(devices[0].midi_io.as_ref().unwrap(), move |_, bytes| {
            let _ = sender.send(bytes.to_vec());
        })
        .unwrap();
    let mut controller = fake.state.lock().unwrap().controller.take().unwrap();
    controller.write_all(&[0x80, 0x80, 0x91, 7, 127]).unwrap();
    let wait = Duration::from_secs(5);
    assert_eq!(received.recv_timeout(wait).unwrap(), [0x91, 7, 127]);

    port.send(&[0x91, 7, 0]).unwrap();
    let light = fake.written.recv_timeout(wait).unwrap();
    assert_eq!(light[2..], [0x91, 7, 0]);

    // Closing it ends its thread.
    drop(port);
    assert!(received.recv_timeout(wait).is_err());
}

#[test]
fn only_controllers_used_before_reconnect() {
    for trusted in [false, true] {
        let fake = fake(State {
            powered: true,
            present: true,
            discovering: true,
            trusted,
            ..State::default()
        });
        fake.bluez.reconnect().unwrap();
        assert_eq!(fake.state.lock().unwrap().connected, trusted);
    }
}

/// Against this computer's own BlueZ: lists the controllers that are on.
///
/// ```sh
/// cargo test -p dj-control real_bluez -- --ignored --nocapture
/// ```
#[test]
#[ignore = "needs Bluetooth"]
#[allow(clippy::print_stdout)]
fn real_bluez_lists_controllers() {
    let mut radio = Radio::new().unwrap();
    for _ in 0..10 {
        radio.look().unwrap();
        std::thread::sleep(Duration::from_millis(500));
    }
    println!("{:?}, ports: {:?}", radio.look().unwrap(), port_names());
}

/// Disconnects this computer's controller, finds it again and connects it, as the list
/// does. The controller must be connected to begin with, and the app closed.
#[test]
#[ignore = "needs a connected Bluetooth controller"]
fn a_real_controller_disconnects_and_connects() {
    let bluez = Bluez::system(CONNECT_TIMEOUT).unwrap();
    let (commands, news) = picking(bluez);
    wait_for(&news, |n| is_listed(n, BluetoothState::Connected));
    let found = Bluez::system(CALL_TIMEOUT).unwrap().look().unwrap();
    let id = found.devices[0].path.to_string();
    commands.send(Command::Disconnect(id.clone())).unwrap();
    wait_for(&news, |n| is_listed(n, BluetoothState::Nearby));
    // Long enough that it's really heard again.
    std::thread::sleep(Duration::from_secs(4));
    commands.send(Command::Connect(id)).unwrap();
    wait_for(&news, |n| matches!(n, BluetoothNews::Connected { .. }));
}
