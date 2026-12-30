// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::mpsc;

use zbus::ObjectPath;

use super::*;

fn decoded(packets: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut decoder = Decoder::default();
    let mut messages = Vec::new();
    for packet in packets {
        decoder.decode(packet, &mut |m| messages.push(m.to_vec()));
    }
    messages
}

#[test]
fn takes_messages_out_of_a_packet() {
    // Two with their own status, then two that repeat it, with and without a timestamp.
    let packet = [
        0x80, 0x81, 0x90, 0x07, 0x7F, 0x82, 0xB1, 0x13, 0x40, 0x83, 0x13, 0x41, 0x13, 0x42,
    ];
    assert_eq!(
        decoded(&[&packet]),
        [
            [0x90, 0x07, 0x7F],
            [0xB1, 0x13, 0x40],
            [0xB1, 0x13, 0x41],
            [0xB1, 0x13, 0x42]
        ]
    );
}

#[test]
fn clock_does_not_disturb_what_it_comes_between() {
    let packet = [0x80, 0x81, 0xB0, 0x01, 0x02, 0x81, 0xF8, 0x82, 0x01, 0x03];
    assert_eq!(
        decoded(&[&packet]),
        [vec![0xB0, 0x01, 0x02], vec![0xF8], vec![0xB0, 0x01, 0x03]]
    );
    let sysex: [&[u8]; 2] = [
        &[0x80, 0x81, 0xF0, 0x01, 0x82, 0xF8],
        &[0x80, 0x02, 0x83, 0xF7],
    ];
    assert_eq!(decoded(&sysex), [vec![0xF8], vec![0xF0, 0x01, 0x02, 0xF7]]);
}

#[test]
fn broken_packets_give_nothing() {
    let broken: [&[u8]; 7] = [
        &[],
        &[0x80],
        &[0x80, 0x80],
        &[0x10, 0x80, 0x90, 0x01, 0x02],
        &[0x80, 0x01, 0x02],
        &[0x80, 0x80, 0x90, 0x01],
        &[0x80, 0x80, 0x90, 0x01, 0x82],
    ];
    assert!(decoded(&broken).is_empty());
}

#[test]
fn what_is_packed_unpacks_the_same() {
    assert_eq!(
        packets(&[0x90, 1, 2], 0x1FFF, 20),
        [[0xBF, 0xFF, 0x90, 1, 2]]
    );
    for length in 0..60 {
        let mut sysex = vec![0xF0];
        sysex.extend((0..length).map(|b| b as u8));
        sysex.push(0xF7);
        let packed = packets(&sysex, 1234, MIN_PACKET);
        assert!(packed.iter().all(|p| p.len() <= MIN_PACKET));
        let packed: Vec<&[u8]> = packed.iter().map(Vec::as_slice).collect();
        assert_eq!(decoded(&packed), [sysex]);
    }
}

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

#[test]
fn finds_connects_and_talks_to_a_controller() {
    use std::io::Write;

    let fake = fake(State {
        powered: true,
        present: true,
        ..State::default()
    });
    let found = fake.bluez.search(Duration::from_secs(10)).unwrap();
    assert_eq!(
        found,
        BluetoothSearch::Connected("DJControl Mix Ultra".into())
    );
    {
        let state = fake.state.lock().unwrap();
        assert!(state.trusted && !state.discovering);
    }

    let devices = fake.bluez.look().unwrap().devices;
    let name = port_name(&devices[0]);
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
fn says_why_no_controller_was_connected() {
    let off = fake(State::default());
    let search = |fake: &Fake| fake.bluez.search(Duration::from_secs(1)).unwrap();
    assert_eq!(search(&off), BluetoothSearch::Off);
    let absent = fake(State {
        powered: true,
        ..State::default()
    });
    assert_eq!(search(&absent), BluetoothSearch::NotFound);
    assert!(!absent.state.lock().unwrap().discovering);
    let refusing = fake(State {
        powered: true,
        present: true,
        refuse: true,
        ..State::default()
    });
    assert!(matches!(search(&refusing), BluetoothSearch::Failed(_)));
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

/// Against this computer's own BlueZ: connects a controller if one is on.
///
/// ```sh
/// cargo test -p dj-control real_bluez -- --ignored --nocapture
/// ```
#[test]
#[ignore = "needs Bluetooth"]
fn real_bluez_answers_a_search() {
    let bluez = Bluez::system(CONNECT_TIMEOUT).unwrap();
    let found = bluez.search(Duration::from_secs(10)).unwrap();
    assert!(!matches!(found, BluetoothSearch::Failed(_)), "{found:?}");
    #[allow(clippy::print_stdout)]
    {
        println!("{found:?}, ports: {:?}", port_names());
    }
}
