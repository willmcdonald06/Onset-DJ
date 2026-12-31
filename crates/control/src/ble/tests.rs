// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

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

fn seen(id: &str, nearby: bool, connected: bool) -> Seen {
    Seen {
        id: id.to_string(),
        name: id.to_uppercase(),
        nearby,
        connected,
    }
}

#[test]
fn listed_controllers_stay_where_they_are() {
    let mut list = List::default();
    let start = Instant::now();
    let states = |list: &List| -> Vec<(String, BluetoothState)> {
        let devices = list.devices.iter();
        devices.map(|d| (d.name.clone(), d.state)).collect()
    };
    // One that was used before but isn't on isn't listed.
    list.update(
        vec![seen("b", true, false), seen("off", false, false)],
        start,
    );
    list.update(vec![seen("a", false, true), seen("b", false, false)], start);
    let expected = [
        ("B".to_string(), BluetoothState::Nearby),
        ("A".to_string(), BluetoothState::Connected),
    ];
    assert_eq!(states(&list), expected);
    list.update(vec![seen("a", false, true)], start + GONE_AFTER * 2);
    assert_eq!(list.devices[0].state, BluetoothState::Gone);
    assert_eq!(list.devices[1].state, BluetoothState::Connected);
}
