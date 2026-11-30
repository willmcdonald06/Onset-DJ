// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! End-to-end check of a controller preset against a fake DDJ-FLX4 made of virtual ALSA
//! MIDI ports. Needs the ALSA sequencer (`/dev/snd/seq`), so it is ignored by default:
//!
//! ```sh
//! cargo test -p dj-control --test virtual_preset -- --ignored
//! ```
#![cfg(target_os = "linux")]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use dj_control::{ControlSettings, Controller, PadMode, UiEvent};
use dj_engine::{DeckId, Engine, EngineConfig, EngineParts};
use midir::os::unix::{VirtualInput, VirtualOutput};
use midir::{MidiInput, MidiOutput};

const FAKE: &str = "DDJ-FLX4 virtual test";

#[test]
#[ignore = "needs the ALSA sequencer"]
fn a_fake_flx4_drives_the_engine_and_gets_lights() {
    let (to_test, received) = mpsc::channel::<Vec<u8>>();
    let mut controls = MidiOutput::new(FAKE)
        .unwrap()
        .create_virtual("MIDI 1")
        .unwrap();
    let lights = MidiInput::new(FAKE)
        .unwrap()
        .create_virtual(
            "MIDI 1",
            move |_, bytes, _| {
                let _ = to_test.send(bytes.to_vec());
            },
            (),
        )
        .unwrap();

    let EngineParts {
        mut engine,
        ui: mut handle,
        control,
        ..
    } = Engine::new(EngineConfig::new(48_000, 4));
    // Deck B's fader was learned before there was a preset.
    let mappings = std::env::temp_dir().join(format!("dj-virtual-preset-{}", std::process::id()));
    std::fs::create_dir_all(&mappings).unwrap();
    std::fs::write(
        mappings.join("ddj-flx4-virtual-test-midi-1.toml"),
        "port = \"DDJ-FLX4 virtual test:MIDI 1\"\n\
         bindings = [{ midi = \"cc 2 0x13\", action = \"deck B fader\" }]\n",
    )
    .unwrap();
    let (to_ui, events) = mpsc::channel();
    let controller = Controller::spawn(
        control,
        ControlSettings {
            port: Some("ddj-flx4 virtual".into()),
            mappings: Some(mappings.clone()),
        },
        to_ui,
    )
    .unwrap();
    let event = |want: &dyn Fn(&UiEvent) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(left) {
                Ok(event) if want(&event) => return event,
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for an event"),
            }
        }
    };
    let connected = event(&|e| matches!(e, UiEvent::Connected { .. }));
    assert!(
        matches!(&connected, UiEvent::Connected { name, built_in: true, learned: 1 }
            if name == "Pioneer DDJ-FLX4"),
        "{connected:?}"
    );
    let light = |want: &[u8]| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match received.recv_timeout(left) {
                Ok(bytes) if bytes == want => return,
                Ok(_) => {}
                Err(_) => panic!("never got {want:02X?}"),
            }
        }
    };
    light(&[
        0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x05, 0x00, 0x50, 0x02, 0xF7,
    ]);

    controls.send(&[0xB0, 0x13, 0x00]).unwrap();
    controls.send(&[0xB0, 0x33, 0x00]).unwrap();
    controls.send(&[0xB6, 0x1F, 0x7F]).unwrap();
    controls.send(&[0xB6, 0x3F, 0x7F]).unwrap();
    controls.send(&[0xB1, 0x13, 0x40]).unwrap();
    controls.send(&[0xB1, 0x33, 0x00]).unwrap();
    controls.send(&[0x91, 0x54, 0x7F]).unwrap();
    controls.send(&[0x98, 0x00, 0x7F]).unwrap();
    controls.send(&[0x99, 0x20, 0x7F]).unwrap();
    let mut buf = vec![0.0; 128 * 4];
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        std::thread::sleep(Duration::from_millis(20));
        engine.process(&mut buf, 128);
        let state = handle.snapshot();
        if state.channels[0].fader == 0.0
            && (state.channels[1].fader - 0.5).abs() < 0.01
            && state.master.crossfader == 1.0
            && state.channels[1].pfl
        {
            break;
        }
        assert!(Instant::now() < deadline, "{state:?}");
    }
    assert_eq!(
        event(&|e| matches!(e, UiEvent::PadMode(..))),
        UiEvent::PadMode(DeckId::B, PadMode::Jump)
    );
    // Deck B's headphone cue button lights up, and goes out at the end.
    light(&[0x91, 0x54, 0x7F]);
    drop(controller);
    light(&[0x91, 0x54, 0x00]);
    drop(lights);
    let _ = std::fs::remove_dir_all(mappings);
}
