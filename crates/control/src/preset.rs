// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Controllers described by a file: which control does what, which lights to keep in
//! step, how the jog wheels feel. Supporting another controller needs no code, only a
//! file in `crates/control/presets` (see that of the DDJ-FLX4) and a line in [`FILES`].
//!
//! Actions are those of MIDI learn ([`Target`]). Not RT-safe; runs on the control
//! thread.

use std::time::{Duration, Instant};

use dj_engine::{Command, DECKS, DeckId, EngineSnapshot};
use serde::Deserialize;

use crate::learn::{DeckTarget, JogFeel, MidiInput, PadMode, Surface, Target};
use crate::{MidiMessage, UiEvent};

/// The presets built in.
const FILES: [&str; 2] = [
    include_str!("../presets/ddj-flx4.toml"),
    include_str!("../presets/hercules-mix-ultra.toml"),
];

/// A switch with several positions can send the same press on two channels at once: the
/// second within this long is the same press.
const SAME_PRESS: Duration = Duration::from_millis(10);
/// A precise fader within this of the middle (as a share of its travel) is at its centre
/// detent, which never lands exactly.
const CENTRE: f32 = 0.002;

/// A preset as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    /// Parts of the MIDI port's name, in lower case.
    ports: Vec<String>,
    /// Messages to send on connecting, as hex bytes.
    #[serde(default)]
    connect: Vec<String>,
    jog: Option<FileJog>,
    #[serde(default)]
    bindings: Vec<FileBinding>,
    #[serde(default)]
    pads: Vec<FilePads>,
    #[serde(default)]
    meters: Vec<FileMeter>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileJog {
    ticks_per_turn: f32,
    /// How fast the record under the platter would turn.
    rpm: f32,
    /// Tempo bend per tick.
    nudge: f32,
    /// How a turn is sent: `offset` counts from 64 (Pioneer), `signed` sends 1 for a
    /// tick forward and 127 for one back (Hercules).
    #[serde(default)]
    encoding: JogEncoding,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum JogEncoding {
    #[default]
    Offset,
    Signed,
}

impl JogEncoding {
    fn steps(self, raw: u8) -> i32 {
        match self {
            JogEncoding::Offset => raw as i32 - 64,
            JogEncoding::Signed => match raw < 64 {
                true => raw as i32,
                false => raw as i32 - 128,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileBinding {
    midi: String,
    action: String,
    /// The CC with the low 7 bits, for a precise (14-bit) control. It comes second.
    lsb: Option<String>,
    /// The control reads the wrong way round.
    #[serde(default)]
    invert: bool,
    /// Other notes whose lights follow this one (SHIFT has lights of its own).
    #[serde(default)]
    also_lights: Vec<String>,
}

/// Eight pads with consecutive notes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePads {
    first: String,
    deck: String,
    /// A pad mode, or `clear hot cue`.
    mode: String,
}

/// A level meter: a CC that takes 0 to 127.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMeter {
    midi: String,
    deck: String,
}

struct Control {
    input: MidiInput,
    lsb: Option<MidiInput>,
    /// The high 7 bits last received.
    msb: u8,
    invert: bool,
    target: Target,
    lights: Vec<(u8, u8)>,
    /// What the lights were last told, to send only changes.
    lit: Option<bool>,
}

struct Meter {
    channel: u8,
    control: u8,
    deck: DeckId,
    level: Option<u8>,
}

pub struct Preset {
    name: String,
    ports: Vec<String>,
    connect: Vec<Vec<u8>>,
    feel: JogFeel,
    jog_encoding: JogEncoding,
    controls: Vec<Control>,
    meters: Vec<Meter>,
    /// The last button pressed, and when, to spot the same press sent twice.
    last_press: Option<(Target, MidiInput, Instant)>,
}

impl Preset {
    /// The preset for a MIDI port, picked by its name.
    pub fn for_port(port: &str) -> Option<Self> {
        let port = port.to_lowercase();
        FILES
            .iter()
            .filter_map(|text| match Preset::parse(text) {
                Ok(preset) => Some(preset),
                // The tests parse every one.
                Err(err) => {
                    tracing::error!("built-in controller preset: {err}");
                    None
                }
            })
            .find(|preset| preset.ports.iter().any(|p| port.contains(p)))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut controls = Vec::new();
        for binding in &file.bindings {
            let input: MidiInput = binding.midi.parse()?;
            let target: Target = binding.action.parse()?;
            if !target.accepts(input) {
                return Err(format!("{input} can't be {target}"));
            }
            let lsb = match &binding.lsb {
                Some(lsb) => Some(lsb.parse()?),
                None => None,
            };
            let mut lights = note_of(input).into_iter().collect::<Vec<_>>();
            for also in &binding.also_lights {
                let light = note_of(also.parse()?).ok_or(format!("{also} isn't a note"))?;
                lights.push(light);
            }
            controls.push(Control::new(input, lsb, binding.invert, target, lights));
        }
        for pads in &file.pads {
            let first: MidiInput = pads.first.parse()?;
            let deck = deck(&pads.deck)?;
            let (channel, note) = note_of(first).ok_or(format!("{first} isn't a note"))?;
            for pad in 0..8 {
                let input = MidiInput::Note {
                    channel,
                    note: note + pad,
                };
                let target = match pads.mode.as_str() {
                    "clear hot cue" => DeckTarget::HotCueClear(pad),
                    mode => {
                        let mode = PadMode::ALL
                            .into_iter()
                            .find(|m| m.name() == mode)
                            .ok_or(format!("no pad mode {mode:?}"))?;
                        DeckTarget::ModePad(mode, pad)
                    }
                };
                let target = Target::Deck(deck, target);
                let lights = vec![(channel, note + pad)];
                controls.push(Control::new(input, None, false, target, lights));
            }
        }
        for (i, control) in controls.iter().enumerate() {
            if controls[..i].iter().any(|c| c.input == control.input) {
                return Err(format!("{} is there twice", control.input));
            }
        }
        let mut meters = Vec::new();
        for meter in &file.meters {
            let MidiInput::Cc { channel, control } = meter.midi.parse()? else {
                return Err(format!("{}: a meter is a cc", meter.midi));
            };
            meters.push(Meter {
                channel,
                control,
                deck: deck(&meter.deck)?,
                level: None,
            });
        }
        Ok(Self {
            name: file.name,
            ports: file.ports,
            connect: file
                .connect
                .iter()
                .map(|message| hex_bytes(message))
                .collect::<Result<_, _>>()?,
            jog_encoding: file
                .jog
                .as_ref()
                .map(|jog| jog.encoding)
                .unwrap_or_default(),
            feel: match file.jog {
                Some(jog) => JogFeel {
                    scratch_seconds: 60.0 / jog.rpm / jog.ticks_per_turn,
                    nudge: jog.nudge,
                },
                None => JogFeel::default(),
            },
            controls,
            meters,
            last_press: None,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// What a control does, for the MIDI monitor.
    pub fn target(&self, input: MidiInput) -> Option<Target> {
        self.controls
            .iter()
            .find(|c| c.input == input || c.lsb == Some(input))
            .map(|c| c.target)
    }

    /// If `input` only has the low bits of a precise control: that control.
    pub fn low_bits_of(&self, input: MidiInput) -> Option<MidiInput> {
        let control = self.controls.iter().find(|c| c.lsb == Some(input))?;
        Some(control.input)
    }

    pub fn on_connect(&self, send: &mut dyn FnMut(&[u8])) {
        for message in &self.connect {
            send(message);
        }
    }

    pub fn on_message(
        &mut self,
        message: &MidiMessage<'_>,
        now: Instant,
        surface: &mut Surface,
        emit: &mut dyn FnMut(Command),
        ui: &mut dyn FnMut(UiEvent),
    ) {
        let Some((input, value, raw)) = MidiInput::from_message(message) else {
            return;
        };
        // The low bits complete a precise control's value.
        if let Some(control) = self.controls.iter_mut().find(|c| c.lsb == Some(input)) {
            let precise = ((control.msb as u16) << 7 | raw as u16) as f32 / 16_383.0;
            let mut value = control.read(precise);
            if (value - 0.5).abs() < CENTRE {
                value = 0.5;
            }
            control.target.act(value, 0, &self.feel, surface, emit, ui);
            return;
        }
        let Some(control) = self.controls.iter_mut().find(|c| c.input == input) else {
            return;
        };
        if control.lsb.is_some() {
            control.msb = raw;
            return;
        }
        let target = control.target;
        if matches!(input, MidiInput::Note { .. }) && value > 0.5 {
            if let Some((last, from, at)) = self.last_press {
                let again = last == target && from != input;
                if again && now.saturating_duration_since(at) < SAME_PRESS {
                    return;
                }
            }
            self.last_press = Some((target, input, now));
        }
        // Jog wheels send as the preset says; other encoders send 1 and 127.
        let steps = match target {
            Target::Deck(..) => self.jog_encoding.steps(raw),
            Target::Global(_) => crate::learn::relative_steps(raw),
        };
        let value = control.read(value);
        target.act(value, steps, &self.feel, surface, emit, ui);
    }

    /// Keep the controller's lights and meters in step. Only changes are sent.
    pub fn update_feedback(
        &mut self,
        state: &EngineSnapshot,
        surface: &Surface,
        send: &mut dyn FnMut(&[u8]),
    ) {
        for control in &mut self.controls {
            let Some(on) = control.target.lit(state, surface) else {
                continue;
            };
            if control.lit != Some(on) {
                control.lit = Some(on);
                light(&control.lights, on, send);
            }
        }
        for meter in &mut self.meters {
            let peak = state.channel(meter.deck).peak.clamp(0.0, 1.0);
            let level = (peak * 127.0).round() as u8;
            if meter.level != Some(level) {
                meter.level = Some(level);
                send(&[0xB0 | meter.channel, meter.control, level]);
            }
        }
    }

    /// Everything off.
    pub fn on_disconnect(&mut self, send: &mut dyn FnMut(&[u8])) {
        for control in &mut self.controls {
            if control.lit.take().is_some() {
                light(&control.lights, false, send);
            }
        }
        for meter in &mut self.meters {
            meter.level = None;
            send(&[0xB0 | meter.channel, meter.control, 0]);
        }
    }
}

impl Control {
    fn new(
        input: MidiInput,
        lsb: Option<MidiInput>,
        invert: bool,
        target: Target,
        lights: Vec<(u8, u8)>,
    ) -> Self {
        Self {
            input,
            lsb,
            msb: 0,
            invert,
            target,
            lights,
            lit: None,
        }
    }

    fn read(&self, value: f32) -> f32 {
        match self.invert {
            true => 1.0 - value,
            false => value,
        }
    }
}

fn light(lights: &[(u8, u8)], on: bool, send: &mut dyn FnMut(&[u8])) {
    let velocity = match on {
        true => 0x7F,
        false => 0x00,
    };
    for (channel, note) in lights {
        send(&[0x90 | channel, *note, velocity]);
    }
}

/// A note's channel and number.
fn note_of(input: MidiInput) -> Option<(u8, u8)> {
    match input {
        MidiInput::Note { channel, note } => Some((channel, note)),
        _ => None,
    }
}

fn deck(letter: &str) -> Result<DeckId, String> {
    (0..DECKS)
        .filter_map(DeckId::from_index)
        .find(|d| d.letter() == letter)
        .ok_or(format!("no deck {letter:?}"))
}

/// `F0 00 40` as bytes.
fn hex_bytes(text: &str) -> Result<Vec<u8>, String> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).map_err(|_| format!("{byte:?} isn't a hex byte")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learn::Learned;
    use crate::route::{BuiltIn, Route, route};
    use dj_engine::{
        ChannelControl, DeckAction, FxControl, FxTarget, HotCue, MasterControl, Transport,
    };

    struct Rig {
        preset: Preset,
        surface: Surface,
        now: Instant,
        commands: Vec<Command>,
        events: Vec<UiEvent>,
    }

    impl Rig {
        fn flx4() -> Self {
            Self::on("DDJ-FLX4:DDJ-FLX4 MIDI 1 28:0")
        }

        /// As macOS and iOS name it over Bluetooth.
        fn mix_ultra() -> Self {
            Self::on("DJControl Mix Ultra Bluetooth")
        }

        fn on(port: &str) -> Self {
            Self {
                preset: Preset::for_port(port).unwrap(),
                surface: Surface::default(),
                now: Instant::now(),
                commands: Vec::new(),
                events: Vec::new(),
            }
        }

        fn send(&mut self, bytes: &[u8]) -> &mut Self {
            self.now += Duration::from_millis(1);
            self.preset.on_message(
                &MidiMessage::parse(bytes),
                self.now,
                &mut self.surface,
                &mut |c| self.commands.push(c),
                &mut |e| self.events.push(e),
            );
            self
        }

        fn taken(&mut self) -> Vec<Command> {
            std::mem::take(&mut self.commands)
        }

        fn lights(&mut self, state: &EngineSnapshot) -> Vec<Vec<u8>> {
            let mut sent = Vec::new();
            self.preset
                .update_feedback(state, &self.surface, &mut |b| sent.push(b.to_vec()));
            sent
        }
    }

    fn deck_a(action: DeckAction) -> Command {
        Command::deck(DeckId::A, action)
    }

    #[test]
    fn the_loop_buttons_do_what_they_say() {
        let mut rig = Rig::flx4();
        for (note, action) in [
            (0x10, DeckAction::LoopIn),
            (0x11, DeckAction::LoopOut),
            // 4BEAT/EXIT, and with SHIFT.
            (0x4D, DeckAction::AutoLoop { beats: 4.0 }),
            (0x50, DeckAction::ReloopExit),
            (0x51, DeckAction::LoopHalve),
            (0x53, DeckAction::LoopDouble),
        ] {
            rig.send(&[0x90, note, 0x7F]).send(&[0x90, note, 0x00]);
            assert_eq!(rig.taken(), [deck_a(action)], "{note:#x}");
            rig.send(&[0x91, note, 0x7F]);
            assert_eq!(rig.taken(), [Command::deck(DeckId::B, action)], "{note:#x}");
        }
    }

    #[test]
    fn every_preset_is_valid_and_named() {
        for text in FILES {
            let preset = Preset::parse(text).unwrap();
            assert!(!preset.ports.is_empty());
            assert!(preset.ports.iter().all(|p| *p == p.to_lowercase()));
        }
        // Linux, macOS and Windows name the port differently.
        for port in ["DDJ-FLX4:DDJ-FLX4 MIDI 1 28:0", "DDJ-FLX4", "2- DDJ-FLX4"] {
            assert_eq!(Preset::for_port(port).unwrap().name(), "Pioneer DDJ-FLX4");
        }
        assert!(Preset::for_port("DJ-505").is_none());
    }

    #[test]
    fn mistakes_in_a_preset_are_found() {
        let parse = |body: &str| Preset::parse(&format!("name = \"x\"\nports = [\"x\"]\n{body}"));
        for bad in [
            "bindings = [{ midi = \"note 1 1\", action = \"deck A fader\" }]",
            "bindings = [{ midi = \"note 1 1\", action = \"deck A polka\" }]",
            "bindings = [{ midi = \"note 1 1\", action = \"back\" },\
             { midi = \"note 1 1\", action = \"quantize\" }]",
            "pads = [{ first = \"note 1 0\", deck = \"A\", mode = \"disco\" }]",
            "pads = [{ first = \"cc 1 0\", deck = \"A\", mode = \"roll\" }]",
            "meters = [{ midi = \"cc 1 0\", deck = \"E\" }]",
            "connect = [\"F0 GG\"]",
            "nonsense = 1",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn both_decks_have_the_same_controls() {
        let preset = Rig::flx4().preset;
        let mut names: [Vec<String>; 2] = Default::default();
        for control in &preset.controls {
            if let Target::Deck(deck, target) = control.target {
                let name = Target::Deck(DeckId::A, target).to_string();
                names[deck.index()].push(name);
            }
        }
        for list in &mut names {
            list.sort();
        }
        assert_eq!(names[0], names[1]);
        assert!(names[0].len() > 80, "{}", names[0].len());
    }

    #[test]
    fn transport_and_mixer() {
        let mut rig = Rig::flx4();
        rig.send(&[0x90, 0x0B, 0x7F]).send(&[0x90, 0x0B, 0x00]);
        assert_eq!(rig.taken(), [deck_a(DeckAction::PlayPause)]);
        rig.send(&[0x91, 0x0C, 0x7F]).send(&[0x91, 0x0C, 0x00]);
        assert_eq!(
            rig.taken(),
            [
                Command::deck(DeckId::B, DeckAction::CuePress),
                Command::deck(DeckId::B, DeckAction::CueRelease)
            ]
        );
        // Precise controls wait for their low bits.
        rig.send(&[0xB0, 0x13, 0x7F]);
        assert!(rig.taken().is_empty());
        rig.send(&[0xB0, 0x33, 0x7F]);
        assert_eq!(
            rig.taken(),
            [Command::channel(DeckId::A, ChannelControl::Fader(1.0))]
        );
        rig.send(&[0xB6, 0x1F, 0x40]).send(&[0xB6, 0x3F, 0x00]);
        assert_eq!(
            rig.taken(),
            [Command::Master(MasterControl::Crossfader(0.5))],
            "the middle is exactly the middle"
        );
        // The filters are both on the mixer's channel.
        rig.send(&[0xB6, 0x18, 0x00]).send(&[0xB6, 0x38, 0x00]);
        assert_eq!(
            rig.taken(),
            [Command::channel(DeckId::B, ChannelControl::Filter(-1.0))]
        );
    }

    #[test]
    fn the_tempo_fader_is_precise_centred_and_the_right_way_up() {
        let mut rig = Rig::flx4();
        let mut tempo = |msb, lsb| {
            rig.send(&[0xB0, 0x00, msb]).send(&[0xB0, 0x20, lsb]);
            match rig.taken()[..] {
                [
                    Command::Deck {
                        action: DeckAction::SetTempo { fader },
                        ..
                    },
                ] => fader,
                ref other => panic!("{other:?}"),
            }
        };
        assert_eq!(tempo(0x00, 0x00), 1.0);
        assert_eq!(tempo(0x7F, 0x7F), -1.0);
        assert_eq!(tempo(0x40, 0x00), 0.0);
        assert!((tempo(0x20, 0x01) - tempo(0x20, 0x00)).abs() < 0.0002);
    }

    /// A fader moved, with learned bindings for its high bits (as made before there was
    /// a preset): the commands sent.
    fn moved_with_learned(learned: &[(&str, &str)], messages: &[[u8; 3]]) -> Vec<Command> {
        let mut rig = Rig::flx4();
        let mut learn = Learned::default();
        for (midi, action) in learned {
            learn.bind(midi.parse().unwrap(), action.parse().unwrap());
        }
        for bytes in messages {
            let message = MidiMessage::parse(bytes);
            let (input, ..) = MidiInput::from_message(&message).unwrap();
            let built_in = BuiltIn {
                target: rig.preset.target(input),
                low_bits_of: rig.preset.low_bits_of(input),
            };
            match route(&learn, input, built_in) {
                Route::Learned => {
                    learn.on_message(
                        &message,
                        &mut rig.surface,
                        &mut |c| rig.commands.push(c),
                        &mut |e| rig.events.push(e),
                    );
                }
                Route::BuiltIn => {
                    rig.send(bytes);
                }
                Route::Drop => {}
            }
        }
        rig.taken()
    }

    #[test]
    fn learned_faders_keep_their_whole_range() {
        let fader = |level| Command::channel(DeckId::A, ChannelControl::Fader(level));
        let up = [[0xB0, 0x13, 0x7F], [0xB0, 0x33, 0x7F]];
        // Learned as what it is anyway: precise, as if it weren't.
        let same = moved_with_learned(&[("cc 1 0x13", "deck A fader")], &up);
        assert_eq!(same, [fader(1.0)]);
        // Learned as something else: that, and the low bits move nothing.
        let other = moved_with_learned(&[("cc 1 0x13", "deck B fader")], &up);
        assert_eq!(
            other,
            [Command::channel(DeckId::B, ChannelControl::Fader(1.0))]
        );
        // Knobs and the tempo fader reach both ends too.
        let eq = moved_with_learned(
            &[
                ("cc 1 0x0F", "deck A eq low"),
                ("cc 1 0x00", "deck A tempo"),
            ],
            &[
                [0xB0, 0x0F, 0x7F],
                [0xB0, 0x2F, 0x7F],
                [0xB0, 0x00, 0x00],
                [0xB0, 0x20, 0x00],
            ],
        );
        assert_eq!(
            eq,
            [
                Command::channel(DeckId::A, ChannelControl::EqLow(1.0)),
                deck_a(DeckAction::SetTempo { fader: 1.0 })
            ]
        );
        // Nothing learned: as ever.
        assert_eq!(moved_with_learned(&[], &up), [fader(1.0)]);
    }

    #[test]
    fn jogs_nudge_scratch_and_search() {
        let mut rig = Rig::flx4();
        let seconds_per_tick = 60.0 / (100.0 / 3.0) / 720.0;
        rig.send(&[0xB0, 0x21, 0x41]);
        assert!(matches!(
            rig.taken()[..],
            [Command::Deck { action: DeckAction::Nudge { amount }, .. }] if amount > 0.0
        ));
        rig.send(&[0x90, 0x36, 0x7F]);
        // A fast spin: far past what could be mistaken for the other encoding.
        rig.send(&[0xB0, 0x22, 0x40 + 60]).send(&[0x90, 0x36, 0x00]);
        let [start, moved, end] = rig.taken()[..] else {
            panic!()
        };
        assert_eq!(start, deck_a(DeckAction::ScratchStart));
        assert_eq!(end, deck_a(DeckAction::ScratchEnd));
        match moved {
            Command::Deck {
                action: DeckAction::ScratchMove { seconds },
                ..
            } => assert!(
                (seconds - 60.0 * seconds_per_tick).abs() < 1e-4,
                "{seconds}"
            ),
            other => panic!("{other:?}"),
        }
        // Still.
        rig.send(&[0xB0, 0x22, 0x40]).send(&[0xB0, 0x29, 0x40]);
        assert!(rig.taken().is_empty());
        rig.send(&[0xB0, 0x29, 0x30]);
        assert!(matches!(
            rig.taken()[..],
            [Command::Deck { action: DeckAction::SeekBy { seconds }, .. }] if seconds < 0.0
        ));
    }

    #[test]
    fn pads_bring_their_mode_with_them() {
        let mut rig = Rig::flx4();
        rig.send(&[0x97, 0x02, 0x7F]).send(&[0x97, 0x02, 0x00]);
        assert_eq!(
            rig.taken(),
            [
                deck_a(DeckAction::HotCuePress(2)),
                deck_a(DeckAction::HotCueRelease(2))
            ]
        );
        assert!(rig.events.is_empty(), "already in that mode");
        // SHIFT clears.
        rig.send(&[0x98, 0x02, 0x7F]);
        assert_eq!(rig.taken(), [deck_a(DeckAction::HotCueClear(2))]);
        // Beat jump pads, without the mode button having been seen.
        rig.send(&[0x97, 0x24, 0x7F]);
        assert_eq!(rig.taken(), [deck_a(DeckAction::BeatJump { beats: 1.0 })]);
        assert_eq!(rig.events, [UiEvent::PadMode(DeckId::A, PadMode::Jump)]);
        // The sampler's are the UI's.
        rig.events.clear();
        rig.send(&[0x99, 0x31, 0x7F]);
        assert_eq!(
            rig.events,
            [
                UiEvent::PadMode(DeckId::B, PadMode::Sampler),
                UiEvent::Pad {
                    deck: DeckId::B,
                    pad: 1,
                    pressed: true
                }
            ]
        );
    }

    #[test]
    fn signed_jogs_turn_both_ways() {
        assert_eq!(JogEncoding::Signed.steps(1), 1);
        assert_eq!(JogEncoding::Signed.steps(2), 2);
        assert_eq!(JogEncoding::Signed.steps(127), -1);
        assert_eq!(JogEncoding::Signed.steps(126), -2);
        assert_eq!(JogEncoding::Offset.steps(0x41), 1);
        let mut rig = Rig::mix_ultra();
        // The edge bends.
        rig.send(&[0xB1, 0x09, 0x01]).send(&[0xB1, 0x09, 0x7F]);
        let [ahead, behind] = rig.taken()[..] else {
            panic!()
        };
        assert!(matches!(
            ahead,
            Command::Deck { deck: DeckId::A, action: DeckAction::Nudge { amount } } if amount > 0.0
        ));
        assert!(matches!(
            behind,
            Command::Deck { deck: DeckId::A, action: DeckAction::Nudge { amount } } if amount < 0.0
        ));
        // The top, touched, scratches: back is back.
        rig.send(&[0x92, 0x08, 0x7F]).send(&[0xB2, 0x0A, 0x7F]);
        let [start, moved] = rig.taken()[..] else {
            panic!()
        };
        assert_eq!(start, Command::deck(DeckId::B, DeckAction::ScratchStart));
        assert!(matches!(
            moved,
            Command::Deck { action: DeckAction::ScratchMove { seconds }, .. } if seconds < 0.0
        ));
    }

    #[test]
    fn the_mix_ultra_has_both_decks_and_their_pads() {
        let mut rig = Rig::mix_ultra();
        let target = |input: &str| {
            rig.preset
                .target(input.parse().unwrap())
                .map(|t| t.to_string())
        };
        for (input, action) in [
            ("note 2 0x07", "deck A play"),
            ("note 3 0x06", "deck B cue"),
            ("note 5 0x06", "deck A start"),
            ("cc 1 0x00", "crossfader"),
            ("cc 3 0x00", "deck B fader"),
            ("cc 2 0x04", "deck A eq high"),
            ("cc 2 0x03", "deck A eq mid"),
            ("cc 2 0x02", "deck A eq low"),
            ("cc 2 0x01", "deck A filter"),
            ("cc 3 0x04", "deck B eq high"),
            ("cc 3 0x03", "deck B eq mid"),
            ("cc 3 0x02", "deck B eq low"),
            ("cc 3 0x01", "deck B filter"),
            ("note 2 0x10", "deck A pad mode loop"),
        ] {
            assert_eq!(target(input).as_deref(), Some(action), "{input}");
        }
        rig.send(&[0x96, 0x02, 0x7F]).send(&[0x96, 0x02, 0x00]);
        assert_eq!(
            rig.taken(),
            [
                deck_a(DeckAction::HotCuePress(2)),
                deck_a(DeckAction::HotCueRelease(2))
            ]
        );
        // SHIFT clears.
        rig.send(&[0x97, 0x0A, 0x7F]);
        assert_eq!(
            rig.taken(),
            [Command::deck(DeckId::B, DeckAction::HotCueClear(2))]
        );
        // LOOP's pads loop until pressed again; under SHIFT they roll while held.
        rig.send(&[0x96, 0x12, 0x7F]).send(&[0x96, 0x12, 0x00]);
        assert_eq!(rig.taken(), [deck_a(DeckAction::BeatLoop { beats: 1.0 })]);
        rig.send(&[0x96, 0x1A, 0x7F]).send(&[0x96, 0x1A, 0x00]);
        assert_eq!(
            rig.taken(),
            [
                deck_a(DeckAction::RollPress { beats: 0.25 }),
                deck_a(DeckAction::RollRelease)
            ]
        );
    }

    #[test]
    fn sampler_and_stem_pads_can_be_swapped() {
        let mut rig = Rig::flx4();
        rig.surface.swap_sampler_stems = true;
        // The SAMPLER button, then its pads.
        rig.send(&[0x90, 0x22, 0x7F]).send(&[0x90, 0x22, 0x00]);
        assert_eq!(rig.events, [UiEvent::PadMode(DeckId::A, PadMode::Stems)]);
        rig.events.clear();
        rig.send(&[0x97, 0x31, 0x7F]).send(&[0x97, 0x31, 0x00]);
        assert_eq!(
            rig.taken(),
            [deck_a(DeckAction::ToggleStem(dj_engine::Stem::ALL[1]))]
        );
        assert!(rig.events.is_empty(), "{:?}", rig.events);
        // Its light, and those of its pads, are of the stems.
        let lights = rig.lights(&EngineSnapshot::default());
        assert!(lights.contains(&vec![0x90, 0x22, 0x7F]));
        assert!(lights.contains(&vec![0x97, 0x30, 0x7F]), "stems play");
        // KEYBOARD, which had the stems, has the sampler.
        rig.send(&[0x97, 0x41, 0x7F]);
        assert_eq!(
            rig.events,
            [
                UiEvent::PadMode(DeckId::A, PadMode::Sampler),
                UiEvent::Pad {
                    deck: DeckId::A,
                    pad: 1,
                    pressed: true
                }
            ]
        );
    }

    #[test]
    fn fx_switch_positions_and_a_press_sent_twice() {
        let mut rig = Rig::flx4();
        let target = |t| Command::Fx(FxControl::SetTarget(t));
        rig.send(&[0x94, 0x10, 0x7F]);
        assert_eq!(rig.taken(), [target(FxTarget::Deck(DeckId::A))]);
        rig.send(&[0x95, 0x11, 0x7F]);
        assert_eq!(rig.taken(), [target(FxTarget::Main)]);
        rig.send(&[0x94, 0x10, 0x00]);
        assert_eq!(rig.taken(), [target(FxTarget::Deck(DeckId::B))]);

        rig.send(&[0x94, 0x47, 0x7F]).send(&[0x95, 0x47, 0x7F]);
        assert_eq!(rig.taken(), [Command::Fx(FxControl::ToggleOn)]);
        rig.now += Duration::from_millis(100);
        rig.send(&[0x95, 0x47, 0x7F]);
        assert_eq!(rig.taken(), [Command::Fx(FxControl::ToggleOn)]);
    }

    #[test]
    fn browsing() {
        let mut rig = Rig::flx4();
        rig.send(&[0xB6, 0x40, 0x01])
            .send(&[0xB6, 0x40, 0x7F])
            .send(&[0x96, 0x41, 0x7F])
            .send(&[0x96, 0x47, 0x7F]);
        assert_eq!(
            rig.events,
            [
                UiEvent::Browse(1),
                UiEvent::Browse(-1),
                UiEvent::BrowsePress,
                UiEvent::Load(DeckId::B)
            ]
        );
    }

    #[test]
    fn lights_follow_the_engine_and_go_out_at_the_end() {
        let mut rig = Rig::flx4();
        let mut state = EngineSnapshot::default();
        rig.lights(&state);
        assert!(rig.lights(&state).is_empty(), "only changes");
        state.decks[0].transport = Transport::Playing;
        state.decks[0].hot_cues[1] = HotCue::Point(0.0);
        let sent = rig.lights(&state);
        // Each also lights under SHIFT.
        for light in [
            [0x90, 0x0B, 0x7F],
            [0x90, 0x47, 0x7F],
            [0x97, 0x01, 0x7F],
            [0x98, 0x01, 0x7F],
        ] {
            assert!(
                sent.contains(&light.to_vec()),
                "{light:02X?} in {sent:02X?}"
            );
        }
        assert_eq!(sent.len(), 4, "{sent:02X?}");
        state.channels[0].peak = 0.5;
        assert_eq!(rig.lights(&state), [vec![0xB0, 0x02, 64]]);

        let mut sent = Vec::new();
        rig.preset.on_disconnect(&mut |b| sent.push(b.to_vec()));
        assert!(sent.contains(&vec![0x90, 0x0B, 0x00]));
        assert!(sent.iter().all(|b| b[2] == 0));
    }

    #[test]
    fn asks_for_the_positions_on_connecting() {
        let mut sent = Vec::new();
        Rig::flx4()
            .preset
            .on_connect(&mut |b| sent.push(b.to_vec()));
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0][0], *sent[0].last().unwrap()), (0xF0, 0xF7));
    }
}
