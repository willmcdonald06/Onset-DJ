// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI learn: mappings made by clicking a control on screen and then moving one on the
//! controller, so any MIDI controller works without code.
//!
//! A [`Learned`] mapping belongs to one controller (by port name) and is saved as TOML in
//! the mappings folder, one file per controller, readable and editable:
//!
//! ```toml
//! port = "DDJ-400"
//! bindings = [
//!   { midi = "note 1 0x0B", action = "deck A play" },
//!   { midi = "cc 1 0x13", action = "deck A fader" },
//! ]
//! ```
//!
//! Learned bindings are checked before a built-in mapping, so they can also change or
//! extend one. Not RT-safe; runs on the control thread.

use std::path::{Path, PathBuf};

use dj_engine::{
    ChannelControl, Command, DECKS, DeckAction, DeckId, EngineSnapshot, FxControl, FxTarget,
    HotCue, MasterControl, STEM_COUNT, SamplerControl, Stem, Transport,
};
use serde::{Deserialize, Serialize};

use crate::{MidiMessage, UiEvent};

/// Which MIDI control a binding listens to. Channels are 0-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidiInput {
    Note { channel: u8, note: u8 },
    Cc { channel: u8, control: u8 },
    PitchBend { channel: u8 },
}

impl MidiInput {
    /// The control a message comes from, and its value: 0..1 for notes (pressed is 1),
    /// CCs and pitch bend; `None` for other messages.
    pub fn from_message(message: &MidiMessage<'_>) -> Option<(Self, f32, u8)> {
        match *message {
            MidiMessage::NoteOn { channel, note, .. } => {
                Some((MidiInput::Note { channel, note }, 1.0, 127))
            }
            MidiMessage::NoteOff { channel, note } => {
                Some((MidiInput::Note { channel, note }, 0.0, 0))
            }
            MidiMessage::ControlChange {
                channel,
                control,
                value,
            } => Some((
                MidiInput::Cc { channel, control },
                value as f32 / 127.0,
                value,
            )),
            MidiMessage::PitchBend { channel, value } => Some((
                MidiInput::PitchBend { channel },
                value as f32 / 16_383.0,
                (value >> 7) as u8,
            )),
            _ => None,
        }
    }
}

impl std::fmt::Display for MidiInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            MidiInput::Note { channel, note } => write!(f, "note {} 0x{note:02X}", channel + 1),
            MidiInput::Cc { channel, control } => write!(f, "cc {} 0x{control:02X}", channel + 1),
            MidiInput::PitchBend { channel } => write!(f, "pitch {}", channel + 1),
        }
    }
}

impl std::str::FromStr for MidiInput {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let number = |word: &str| -> Result<u8, String> {
            let parsed = match word.strip_prefix("0x").or(word.strip_prefix("0X")) {
                Some(hex) => u8::from_str_radix(hex, 16),
                None => word.parse(),
            };
            parsed.map_err(|_| format!("{word:?} isn't a number"))
        };
        let channel = |word: &str| -> Result<u8, String> {
            match number(word)? {
                c @ 1..=16 => Ok(c - 1),
                c => Err(format!("channel {c} isn't 1-16")),
            }
        };
        match words.as_slice() {
            ["note", ch, n] => Ok(MidiInput::Note {
                channel: channel(ch)?,
                note: number(n)?,
            }),
            ["cc", ch, n] => Ok(MidiInput::Cc {
                channel: channel(ch)?,
                control: number(n)?,
            }),
            ["pitch", ch] => Ok(MidiInput::PitchBend {
                channel: channel(ch)?,
            }),
            _ => Err(format!(
                "{text:?} isn't \"note CH NUM\", \"cc CH NUM\" or \"pitch CH\""
            )),
        }
    }
}

/// What a deck's eight pads do, as picked by the tabs above them on screen (or by
/// learned pad mode buttons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PadMode {
    #[default]
    HotCue,
    /// Loops that stay on until their pad is pressed again.
    Loop,
    /// Loops while held, the track carrying on underneath.
    Roll,
    Jump,
    /// Fixing the beatgrid by hand.
    Grid,
    /// Pads 1–4 mute and unmute the stems; 5–8 play one alone.
    Stems,
    /// The shared sampler bank.
    Sampler,
}

impl PadMode {
    pub const ALL: [PadMode; 7] = [
        PadMode::HotCue,
        PadMode::Loop,
        PadMode::Roll,
        PadMode::Jump,
        PadMode::Grid,
        PadMode::Stems,
        PadMode::Sampler,
    ];

    fn named(name: &str) -> Option<Self> {
        PadMode::ALL.into_iter().find(|m| m.name() == name.trim())
    }

    /// The name in learned mapping files.
    pub fn name(self) -> &'static str {
        match self {
            PadMode::HotCue => "hot cue",
            PadMode::Loop => "loop",
            PadMode::Roll => "roll",
            PadMode::Jump => "jump",
            PadMode::Grid => "grid",
            PadMode::Stems => "stems",
            PadMode::Sampler => "sampler",
        }
    }
}

/// Beat loop pad lengths in beats, matching the on-screen pads.
pub const LOOP_BEATS: [f32; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
/// Roll pad lengths in beats, matching the on-screen pads.
pub const ROLL_BEATS: [f32; 8] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
/// Beat jump pads: back on the top row, forward on the bottom, matching the screen.
pub const JUMP_BEATS: [f32; 8] = [-1.0, -2.0, -4.0, -8.0, 1.0, 2.0, 4.0, 8.0];

/// What learned controls need to know beyond the engine state: each deck's pad mode
/// (told by the UI, or changed by a learned pad mode button) and whether its platter
/// is touched. Kept by the control thread across reconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Surface {
    pub pad_mode: [PadMode; DECKS],
    /// The UI has its own say in the next pad press (DELETE armed, say), so pads go
    /// to the UI rather than straight to the engine.
    pub pads_to_ui: [bool; DECKS],
    pub jog_touched: [bool; DECKS],
    /// The controller's FX target switches.
    pub fx_switches: [bool; DECKS],
    /// The controller's sampler buttons and pads do stems, and its stem ones the sampler.
    pub swap_sampler_stems: bool,
}

impl Surface {
    /// The mode a controller's button or pad for `mode` is for.
    fn mode(&self, mode: PadMode) -> PadMode {
        match (self.swap_sampler_stems, mode) {
            (true, PadMode::Sampler) => PadMode::Stems,
            (true, PadMode::Stems) => PadMode::Sampler,
            _ => mode,
        }
    }

    /// What to learn for a control to end up doing `target`.
    pub(crate) fn learnable(&self, target: Target) -> Target {
        match target {
            Target::Deck(deck, DeckTarget::PadMode(mode)) => {
                Target::Deck(deck, DeckTarget::PadMode(self.mode(mode)))
            }
            other => other,
        }
    }
}

/// A function on one deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeckTarget {
    Play,
    Cue,
    Sync,
    KeyLock,
    /// Always this hot cue, whatever the pad mode. 0-based.
    HotCue(u8),
    /// One of the deck's eight pads, doing whatever the deck's pad mode says, as the
    /// on-screen pad does. 0-based.
    Pad(u8),
    /// A button that switches the deck's pads to a mode.
    PadMode(PadMode),
    Loop,
    LoopHalve,
    LoopDouble,
    LoopIn,
    LoopOut,
    Reloop,
    Slip,
    Reverse,
    HeadphoneCue,
    Load,
    Tempo,
    Fader,
    Trim,
    EqLow,
    EqMid,
    EqHigh,
    Filter,
    /// A jog wheel or encoder: scratches while its platter is touched, else bends the
    /// tempo.
    Jog,
    /// The jog wheel's touch sensor: a hand on top holds the record to scratch.
    JogTouch,
    /// A jog wheel that moves quickly through the track.
    JogSearch,
    /// Clear this hot cue. 0-based.
    HotCueClear(u8),
    /// A pad on a controller whose pads say which mode they are in: switches the deck's
    /// pads to that mode, then acts as the pad. 0-based.
    ModePad(PadMode, u8),
    /// Next tempo range.
    TempoRange,
    /// Back to the start of the track.
    Start,
    /// Four beats back or forward.
    JumpBack,
    JumpForward,
}

/// A function not tied to a deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlobalTarget {
    Quantize,
    FxOn,
    FxNext,
    FxTap,
    FxLevel,
    MainLevel,
    PhonesLevel,
    CueMix,
    /// 0-based.
    SamplerPad(u8),
    SamplerLevel,
    /// An encoder that moves the browser selection.
    Browse,
    BrowsePress,
    /// Leave the browser.
    Back,
    FxPrevious,
    FxShorter,
    FxLonger,
    /// A switch that sends the FX to a deck; with both A's and B's on, to the main mix.
    FxSwitch(DeckId),
    Crossfader,
}

/// What a learned control does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Deck(DeckId, DeckTarget),
    Global(GlobalTarget),
}

/// How a target reads its control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Acts on press (and some on release).
    Button,
    /// An absolute position, 0..1.
    Level,
    /// An endless encoder: steps up or down.
    Relative,
}

const DECK_TARGETS: [(&str, DeckTarget); 28] = [
    ("play", DeckTarget::Play),
    ("cue", DeckTarget::Cue),
    ("sync", DeckTarget::Sync),
    ("key lock", DeckTarget::KeyLock),
    ("loop", DeckTarget::Loop),
    ("loop halve", DeckTarget::LoopHalve),
    ("loop double", DeckTarget::LoopDouble),
    ("loop in", DeckTarget::LoopIn),
    ("loop out", DeckTarget::LoopOut),
    ("reloop", DeckTarget::Reloop),
    ("slip", DeckTarget::Slip),
    ("reverse", DeckTarget::Reverse),
    ("headphone cue", DeckTarget::HeadphoneCue),
    ("load", DeckTarget::Load),
    ("tempo", DeckTarget::Tempo),
    ("fader", DeckTarget::Fader),
    ("trim", DeckTarget::Trim),
    ("eq low", DeckTarget::EqLow),
    ("eq mid", DeckTarget::EqMid),
    ("eq high", DeckTarget::EqHigh),
    ("filter", DeckTarget::Filter),
    ("jog", DeckTarget::Jog),
    ("jog touch", DeckTarget::JogTouch),
    ("jog search", DeckTarget::JogSearch),
    ("tempo range", DeckTarget::TempoRange),
    ("start", DeckTarget::Start),
    ("jump back", DeckTarget::JumpBack),
    ("jump forward", DeckTarget::JumpForward),
];

const GLOBAL_TARGETS: [(&str, GlobalTarget); 18] = [
    ("quantize", GlobalTarget::Quantize),
    ("fx on", GlobalTarget::FxOn),
    ("fx next", GlobalTarget::FxNext),
    ("fx tap", GlobalTarget::FxTap),
    ("fx level", GlobalTarget::FxLevel),
    ("main level", GlobalTarget::MainLevel),
    ("phones level", GlobalTarget::PhonesLevel),
    ("cue mix", GlobalTarget::CueMix),
    ("sampler level", GlobalTarget::SamplerLevel),
    ("browse", GlobalTarget::Browse),
    ("browse press", GlobalTarget::BrowsePress),
    ("back", GlobalTarget::Back),
    ("fx previous", GlobalTarget::FxPrevious),
    ("fx shorter", GlobalTarget::FxShorter),
    ("fx longer", GlobalTarget::FxLonger),
    ("fx switch a", GlobalTarget::FxSwitch(DeckId::A)),
    ("fx switch b", GlobalTarget::FxSwitch(DeckId::B)),
    ("crossfader", GlobalTarget::Crossfader),
];

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Target::Deck(deck, DeckTarget::HotCue(n)) => {
                write!(f, "deck {deck:?} hot cue {}", n + 1)
            }
            Target::Deck(deck, DeckTarget::HotCueClear(n)) => {
                write!(f, "deck {deck:?} clear hot cue {}", n + 1)
            }
            Target::Deck(deck, DeckTarget::Pad(n)) => write!(f, "deck {deck:?} pad {}", n + 1),
            Target::Deck(deck, DeckTarget::ModePad(mode, n)) => {
                write!(f, "deck {deck:?} pad {} as {}", n + 1, mode.name())
            }
            Target::Deck(deck, DeckTarget::PadMode(mode)) => {
                write!(f, "deck {deck:?} pad mode {}", mode.name())
            }
            Target::Deck(deck, target) => {
                let name = DECK_TARGETS
                    .iter()
                    .find(|(_, t)| *t == target)
                    .map_or("?", |(name, _)| *name);
                write!(f, "deck {deck:?} {name}")
            }
            Target::Global(GlobalTarget::SamplerPad(n)) => write!(f, "sampler {}", n + 1),
            Target::Global(target) => {
                let name = GLOBAL_TARGETS
                    .iter()
                    .find(|(_, t)| *t == target)
                    .map_or("?", |(name, _)| *name);
                write!(f, "{name}")
            }
        }
    }
}

impl std::str::FromStr for Target {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let text = text.trim().to_ascii_lowercase();
        let pad = |rest: &str| -> Option<u8> {
            rest.trim()
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=8).contains(n))
                .map(|n| n - 1)
        };
        if let Some(rest) = text.strip_prefix("deck ") {
            let (deck, name) = match rest.split_once(' ') {
                Some(("a", name)) => (DeckId::A, name),
                Some(("b", name)) => (DeckId::B, name),
                Some(("c", name)) => (DeckId::C, name),
                Some(("d", name)) => (DeckId::D, name),
                _ => return Err(format!("{text:?}: decks are A, B, C or D")),
            };
            if let Some(n) = name.strip_prefix("hot cue ").and_then(pad) {
                return Ok(Target::Deck(deck, DeckTarget::HotCue(n)));
            }
            if let Some(n) = name.strip_prefix("clear hot cue ").and_then(pad) {
                return Ok(Target::Deck(deck, DeckTarget::HotCueClear(n)));
            }
            if let Some((n, mode)) = name
                .strip_prefix("pad ")
                .and_then(|rest| rest.split_once(" as "))
            {
                return match (pad(n), PadMode::named(mode)) {
                    (Some(n), Some(mode)) => Ok(Target::Deck(deck, DeckTarget::ModePad(mode, n))),
                    _ => Err(format!("{text:?} isn't \"pad 1-8 as MODE\"")),
                };
            }
            if let Some(mode) = name.strip_prefix("pad mode ") {
                return PadMode::named(mode)
                    .map(|m| Target::Deck(deck, DeckTarget::PadMode(m)))
                    .ok_or_else(|| format!("{text:?}: no pad mode {mode:?}"));
            }
            if let Some(n) = name.strip_prefix("pad ").and_then(pad) {
                return Ok(Target::Deck(deck, DeckTarget::Pad(n)));
            }
            return DECK_TARGETS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, t)| Target::Deck(deck, *t))
                .ok_or_else(|| format!("{text:?} isn't a deck control"));
        }
        if let Some(n) = text.strip_prefix("sampler ").and_then(pad) {
            return Ok(Target::Global(GlobalTarget::SamplerPad(n)));
        }
        GLOBAL_TARGETS
            .iter()
            .find(|(n, _)| *n == text)
            .map(|(_, t)| Target::Global(*t))
            .ok_or_else(|| format!("{text:?} isn't a known control"))
    }
}

impl Target {
    fn kind(self) -> Kind {
        match self {
            Target::Deck(_, DeckTarget::Jog | DeckTarget::JogSearch)
            | Target::Global(GlobalTarget::Browse) => Kind::Relative,
            Target::Deck(
                _,
                DeckTarget::Tempo
                | DeckTarget::Fader
                | DeckTarget::Trim
                | DeckTarget::EqLow
                | DeckTarget::EqMid
                | DeckTarget::EqHigh
                | DeckTarget::Filter,
            )
            | Target::Global(
                GlobalTarget::FxLevel
                | GlobalTarget::MainLevel
                | GlobalTarget::PhonesLevel
                | GlobalTarget::CueMix
                | GlobalTarget::SamplerLevel
                | GlobalTarget::Crossfader,
            ) => Kind::Level,
            _ => Kind::Button,
        }
    }

    /// Whether more than one MIDI control can drive this one: a jog wheel's side and top.
    pub fn takes_many_inputs(self) -> bool {
        matches!(self, Target::Deck(_, DeckTarget::Jog))
    }

    /// Whether the control can bind to `input`: levels need a CC or pitch bend, endless
    /// encoders a CC. Buttons take anything.
    pub fn accepts(self, input: MidiInput) -> bool {
        match (self.kind(), input) {
            (Kind::Button, _) => true,
            (Kind::Level, MidiInput::Note { .. }) => false,
            (Kind::Level, _) => true,
            (Kind::Relative, MidiInput::Cc { .. }) => true,
            (Kind::Relative, _) => false,
        }
    }

    /// Act on the control's new value: `value` is 0..1, and `steps` how far a relative
    /// encoder turned.
    pub(crate) fn act(
        self,
        value: f32,
        steps: i32,
        feel: &JogFeel,
        surface: &mut Surface,
        emit: &mut dyn FnMut(Command),
        ui: &mut dyn FnMut(UiEvent),
    ) {
        let pressed = value >= 0.5;
        let centred = value * 2.0 - 1.0;
        let deck = |deck, action| Command::deck(deck, action);
        let channel = |deck, control| Command::channel(deck, control);
        match self {
            Target::Deck(d, target) => match target {
                DeckTarget::Play if pressed => emit(deck(d, DeckAction::PlayPause)),
                DeckTarget::Cue => match pressed {
                    true => emit(deck(d, DeckAction::CuePress)),
                    false => emit(deck(d, DeckAction::CueRelease)),
                },
                DeckTarget::Sync if pressed => emit(deck(d, DeckAction::ToggleSyncLock)),
                DeckTarget::KeyLock if pressed => emit(deck(d, DeckAction::ToggleKeyLock)),
                DeckTarget::HotCue(n) => match pressed {
                    true => emit(deck(d, DeckAction::HotCuePress(n as usize))),
                    false => emit(deck(d, DeckAction::HotCueRelease(n as usize))),
                },
                DeckTarget::Pad(n) => press_pad(d, n as usize, pressed, surface, emit, ui),
                DeckTarget::PadMode(mode) if pressed => {
                    let mode = surface.mode(mode);
                    surface.pad_mode[d.index()] = mode;
                    ui(UiEvent::PadMode(d, mode));
                }
                DeckTarget::JogTouch => {
                    let touched = &mut surface.jog_touched[d.index()];
                    if pressed != *touched {
                        *touched = pressed;
                        emit(deck(
                            d,
                            match pressed {
                                true => DeckAction::ScratchStart,
                                false => DeckAction::ScratchEnd,
                            },
                        ));
                    }
                }
                DeckTarget::Loop if pressed => emit(deck(d, DeckAction::AutoLoop { beats: 4.0 })),
                DeckTarget::LoopHalve if pressed => emit(deck(d, DeckAction::LoopHalve)),
                DeckTarget::LoopDouble if pressed => emit(deck(d, DeckAction::LoopDouble)),
                DeckTarget::LoopIn if pressed => emit(deck(d, DeckAction::LoopIn)),
                DeckTarget::LoopOut if pressed => emit(deck(d, DeckAction::LoopOut)),
                DeckTarget::Reloop if pressed => emit(deck(d, DeckAction::ReloopExit)),
                DeckTarget::Slip if pressed => emit(deck(d, DeckAction::ToggleSlipMode)),
                DeckTarget::Reverse if pressed => emit(deck(d, DeckAction::ToggleReverse)),
                DeckTarget::HeadphoneCue if pressed => emit(channel(d, ChannelControl::TogglePfl)),
                DeckTarget::Load if pressed => ui(UiEvent::Load(d)),
                DeckTarget::Tempo => emit(deck(d, DeckAction::SetTempo { fader: centred })),
                DeckTarget::Fader => emit(channel(d, ChannelControl::Fader(value))),
                DeckTarget::Trim => emit(channel(d, ChannelControl::Trim(value))),
                DeckTarget::EqLow => emit(channel(d, ChannelControl::EqLow(value))),
                DeckTarget::EqMid => emit(channel(d, ChannelControl::EqMid(value))),
                DeckTarget::EqHigh => emit(channel(d, ChannelControl::EqHigh(value))),
                DeckTarget::Filter => emit(channel(d, ChannelControl::Filter(centred))),
                DeckTarget::ModePad(mode, n) => {
                    let mode = surface.mode(mode);
                    if pressed && surface.pad_mode[d.index()] != mode {
                        surface.pad_mode[d.index()] = mode;
                        ui(UiEvent::PadMode(d, mode));
                    }
                    press_pad(d, n as usize, pressed, surface, emit, ui);
                }
                DeckTarget::HotCueClear(n) if pressed => {
                    emit(deck(d, DeckAction::HotCueClear(n as usize)))
                }
                DeckTarget::TempoRange if pressed => emit(deck(d, DeckAction::CycleTempoRange)),
                DeckTarget::Start if pressed => emit(deck(d, DeckAction::JumpTo { frame: 0.0 })),
                DeckTarget::JumpBack if pressed => {
                    emit(deck(d, DeckAction::BeatJump { beats: -4.0 }))
                }
                DeckTarget::JumpForward if pressed => {
                    emit(deck(d, DeckAction::BeatJump { beats: 4.0 }))
                }
                DeckTarget::JogSearch if steps != 0 => emit(deck(
                    d,
                    DeckAction::SeekBy {
                        seconds: steps as f32 * feel.scratch_seconds * SEARCH_SPEED,
                    },
                )),
                DeckTarget::Jog => {
                    let steps = steps as f32;
                    if steps != 0.0 {
                        let action = match surface.jog_touched[d.index()] {
                            true => DeckAction::ScratchMove {
                                seconds: steps * feel.scratch_seconds,
                            },
                            false => DeckAction::Nudge {
                                amount: steps * feel.nudge,
                            },
                        };
                        emit(deck(d, action));
                    }
                }
                _ => {}
            },
            Target::Global(target) => match target {
                GlobalTarget::Quantize if pressed => emit(Command::ToggleQuantize),
                GlobalTarget::FxOn if pressed => emit(Command::Fx(FxControl::ToggleOn)),
                GlobalTarget::FxNext if pressed => emit(Command::Fx(FxControl::StepKind(1))),
                GlobalTarget::FxTap if pressed => emit(Command::Fx(FxControl::Tap)),
                GlobalTarget::FxLevel => emit(Command::Fx(FxControl::SetLevel(value))),
                GlobalTarget::MainLevel => emit(Command::Master(MasterControl::MainLevel(value))),
                GlobalTarget::PhonesLevel => {
                    emit(Command::Master(MasterControl::PhonesLevel(value)))
                }
                GlobalTarget::CueMix => emit(Command::Master(MasterControl::CueMix(value))),
                GlobalTarget::SamplerPad(n) => match pressed {
                    true => emit(Command::Sampler(SamplerControl::Press(n as usize))),
                    false => emit(Command::Sampler(SamplerControl::Release(n as usize))),
                },
                GlobalTarget::SamplerLevel => {
                    emit(Command::Sampler(SamplerControl::SetLevel(value)))
                }
                GlobalTarget::Back if pressed => ui(UiEvent::Back),
                GlobalTarget::FxPrevious if pressed => emit(Command::Fx(FxControl::StepKind(-1))),
                GlobalTarget::FxShorter if pressed => emit(Command::Fx(FxControl::StepBeats(-1))),
                GlobalTarget::FxLonger if pressed => emit(Command::Fx(FxControl::StepBeats(1))),
                GlobalTarget::FxSwitch(d) => {
                    surface.fx_switches[d.index()] = pressed;
                    let on = surface.fx_switches;
                    let target = match (on[DeckId::A.index()], on[DeckId::B.index()]) {
                        (true, true) => Some(FxTarget::Main),
                        (true, false) => Some(FxTarget::Deck(DeckId::A)),
                        (false, true) => Some(FxTarget::Deck(DeckId::B)),
                        // Between positions.
                        (false, false) => None,
                    };
                    if let Some(target) = target {
                        emit(Command::Fx(FxControl::SetTarget(target)));
                    }
                }
                GlobalTarget::Crossfader => emit(Command::Master(MasterControl::Crossfader(value))),
                GlobalTarget::Browse => {
                    if steps != 0 {
                        ui(UiEvent::Browse(steps));
                    }
                }
                GlobalTarget::BrowsePress if pressed => ui(UiEvent::BrowsePress),
                _ => {}
            },
        }
    }

    /// Whether the target's LED should be lit, for targets that have a state.
    pub(crate) fn lit(self, state: &EngineSnapshot, surface: &Surface) -> Option<bool> {
        match self {
            Target::Deck(deck, target) => {
                let d = state.deck(deck);
                match target {
                    DeckTarget::Pad(n) => Some(pad_lit(
                        surface.pad_mode[deck.index()],
                        n as usize,
                        deck,
                        state,
                    )),
                    DeckTarget::ModePad(mode, n) => {
                        Some(pad_lit(surface.mode(mode), n as usize, deck, state))
                    }
                    // On the cue point, or being held.
                    DeckTarget::Cue => Some(
                        d.track.is_some()
                            && (d.transport == Transport::CuePreview
                                || (d.transport == Transport::Stopped && d.position == d.cue)),
                    ),
                    DeckTarget::LoopIn => Some(d.loop_in.is_some() || d.loop_active),
                    DeckTarget::LoopOut => Some(d.loop_active),
                    DeckTarget::PadMode(mode) => {
                        Some(surface.pad_mode[deck.index()] == surface.mode(mode))
                    }
                    DeckTarget::Play => Some(d.transport == Transport::Playing),
                    DeckTarget::Sync => Some(d.sync_lock),
                    DeckTarget::KeyLock => Some(d.key_lock),
                    DeckTarget::HotCue(n) | DeckTarget::HotCueClear(n) => {
                        Some(d.hot_cues.get(n as usize).is_some_and(HotCue::is_set))
                    }
                    DeckTarget::Loop | DeckTarget::Reloop => Some(d.loop_active),
                    DeckTarget::Slip => Some(d.slip_mode),
                    DeckTarget::Reverse => Some(d.reverse),
                    DeckTarget::HeadphoneCue => Some(state.channel(deck).pfl),
                    _ => None,
                }
            }
            Target::Global(target) => match target {
                GlobalTarget::Quantize => Some(state.quantize),
                GlobalTarget::FxOn => Some(state.fx.on),
                GlobalTarget::SamplerPad(n) => Some(
                    state
                        .sampler
                        .slots
                        .get(n as usize)
                        .is_some_and(|s| s.playing),
                ),
                _ => None,
            },
        }
    }
}

/// Whether a pad's light is on, in a pad mode.
fn pad_lit(mode: PadMode, n: usize, deck: DeckId, state: &EngineSnapshot) -> bool {
    let d = state.deck(deck);
    match mode {
        PadMode::HotCue => d.hot_cues.get(n).is_some_and(HotCue::is_set),
        PadMode::Loop => {
            let looped = d.loop_region.filter(|_| d.loop_active && !d.rolling);
            looped.zip(d.grid).is_some_and(|(region, grid)| {
                let beats = (region.len() / grid.period) as f32;
                (beats - LOOP_BEATS[n % 8]).abs() < 0.001
            })
        }
        PadMode::Roll => d.rolling,
        PadMode::Jump | PadMode::Grid => false,
        PadMode::Stems => {
            let stem = n % STEM_COUNT;
            match n < STEM_COUNT {
                true => !d.stems.muted[stem],
                false => (0..STEM_COUNT).all(|s| d.stems.muted[s] == (s != stem)),
            }
        }
        PadMode::Sampler => state.sampler.slots.get(n).is_some_and(|s| s.playing),
    }
}

/// How a controller's jog wheels feel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JogFeel {
    /// Track time per step while scratching.
    pub scratch_seconds: f32,
    /// Tempo bend per step.
    pub nudge: f32,
}

impl Default for JogFeel {
    fn default() -> Self {
        Self {
            scratch_seconds: JOG_SCRATCH_SECONDS,
            nudge: JOG_NUDGE,
        }
    }
}

/// How much faster than scratching a searching jog wheel moves through the track.
const SEARCH_SPEED: f32 = 8.0;
/// Tempo bend per jog step.
const JOG_NUDGE: f32 = 0.002;
/// Track time per jog step while scratching: a record at 45 rpm on a platter sending
/// 512 steps a turn (as the DJ-505 does).
const JOG_SCRATCH_SECONDS: f32 = (60.0 / 45.0) / 512.0;

/// A learned pad, pressed or let go: what the on-screen pad does in the deck's pad
/// mode. Modes the engine handles alone go straight there (no waiting for a frame);
/// the rest, and presses the UI has a say in, go to the UI.
fn press_pad(
    deck: DeckId,
    pad: usize,
    pressed: bool,
    surface: &Surface,
    emit: &mut dyn FnMut(Command),
    ui: &mut dyn FnMut(UiEvent),
) {
    let i = deck.index();
    let mode = surface.pad_mode[i];
    if surface.pads_to_ui[i] || matches!(mode, PadMode::Grid | PadMode::Sampler) {
        ui(UiEvent::Pad { deck, pad, pressed });
        return;
    }
    let action = match (mode, pressed) {
        (PadMode::HotCue, true) => DeckAction::HotCuePress(pad),
        (PadMode::HotCue, false) => DeckAction::HotCueRelease(pad),
        (PadMode::Loop, true) => DeckAction::BeatLoop {
            beats: LOOP_BEATS[pad % 8],
        },
        (PadMode::Roll, true) => DeckAction::RollPress {
            beats: ROLL_BEATS[pad % 8],
        },
        (PadMode::Roll, false) => DeckAction::RollRelease,
        (PadMode::Jump, true) => DeckAction::BeatJump {
            beats: JUMP_BEATS[pad % 8],
        },
        (PadMode::Stems, true) => match pad < STEM_COUNT {
            true => DeckAction::ToggleStem(Stem::ALL[pad]),
            false => DeckAction::SoloStem(Stem::ALL[(pad - STEM_COUNT) % STEM_COUNT]),
        },
        _ => return,
    };
    emit(Command::deck(deck, action));
}

/// Steps from a relative encoder. Controllers send either two's complement (1 = +1,
/// 127 = −1) or centred on 64 (65 = +1, 63 = −1); the reading with the smaller step is
/// almost always the right one, as encoders send small steps.
pub fn relative_steps(raw: u8) -> i32 {
    let raw = raw as i32;
    let twos = match raw < 64 {
        true => raw,
        false => raw - 128,
    };
    let centred = raw - 64;
    match twos.abs() <= centred.abs() {
        true => twos,
        false => centred,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub input: MidiInput,
    pub target: Target,
}

/// One controller's learned bindings, and where they are saved.
#[derive(Debug, Clone, Default)]
pub struct Learned {
    pub port: String,
    pub bindings: Vec<Binding>,
    path: Option<PathBuf>,
    /// LED state last sent per binding (by index), to send only changes.
    lit: Vec<Option<bool>>,
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    port: String,
    #[serde(default)]
    bindings: Vec<FileBinding>,
}

#[derive(Serialize, Deserialize)]
struct FileBinding {
    midi: String,
    action: String,
}

impl Learned {
    /// The learned mapping for `port` in `folder`, or an empty one that will be saved
    /// there. Problems with the file are logged and its bad lines skipped.
    pub fn load(folder: &Path, port: &str) -> Self {
        let path = folder.join(file_name(port));
        let mut learned = Learned {
            port: port_key(port).to_string(),
            path: Some(path.clone()),
            ..Learned::default()
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return learned,
            Err(err) => {
                tracing::warn!("can't read {}: {err}", path.display());
                return learned;
            }
        };
        let file: File = match toml::from_str(&text) {
            Ok(file) => file,
            Err(err) => {
                tracing::warn!("{} isn't valid: {err}", path.display());
                return learned;
            }
        };
        for binding in file.bindings {
            match (binding.midi.parse(), binding.action.parse()) {
                (Ok(input), Ok(target)) => {
                    learned.bind(input, target);
                }
                (Err(err), _) | (_, Err(err)) => {
                    tracing::warn!("{}: skipping a binding: {err}", path.display())
                }
            }
        }
        learned
    }

    /// Bind `input` to `target`, replacing what either was bound to before (one
    /// control per function and one function per control).
    ///
    /// A jog is the exception: it keeps every control it was learned from, as a platter
    /// sends a different CC when turned by its side (nudge) than by its top (scratch).
    /// Returns whether anything changed.
    pub fn bind(&mut self, input: MidiInput, target: Target) -> bool {
        let binding = Binding { input, target };
        if self.bindings.contains(&binding) {
            return false;
        }
        let shared = target.takes_many_inputs();
        self.bindings
            .retain(|b| b.input != input && (shared || b.target != target));
        self.bindings.push(binding);
        self.lit.clear();
        true
    }

    /// What `input` was learned to do.
    pub fn target(&self, input: MidiInput) -> Option<Target> {
        let binding = self.bindings.iter().find(|b| b.input == input)?;
        Some(binding.target)
    }

    pub fn clear(&mut self) {
        self.bindings.clear();
        self.lit.clear();
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let file = File {
            port: self.port.clone(),
            bindings: self
                .bindings
                .iter()
                .map(|b| FileBinding {
                    midi: b.input.to_string(),
                    action: b.target.to_string(),
                })
                .collect(),
        };
        let body = toml::to_string(&file).map_err(std::io::Error::other)?;
        let text = format!(
            "# Learned MIDI mapping for {:?}, written by MIDI learn. Edit freely:\n\
             # midi is \"note CH NUM\", \"cc CH NUM\" or \"pitch CH\"; see docs/MANUAL.md for\n\
             # the action names.\n\n{body}",
            self.port
        );
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".tmp");
        std::fs::write(&temporary, text)?;
        std::fs::rename(&temporary, path)
    }

    /// Handle a message if a learned binding wants it. Returns whether one did.
    pub fn on_message(
        &mut self,
        message: &MidiMessage<'_>,
        surface: &mut Surface,
        emit: &mut dyn FnMut(Command),
        ui: &mut dyn FnMut(UiEvent),
    ) -> bool {
        let Some((input, value, raw)) = MidiInput::from_message(message) else {
            return false;
        };
        let Some(binding) = self.bindings.iter().find(|b| b.input == input) else {
            return false;
        };
        let steps = relative_steps(raw);
        let feel = JogFeel::default();
        binding.target.act(value, steps, &feel, surface, emit, ui);
        true
    }

    /// Light the LEDs of learned buttons that have a state, by sending their note back
    /// (127 on, 0 off), which most controllers understand. Only changes are sent.
    pub fn update_feedback(
        &mut self,
        state: &EngineSnapshot,
        surface: &Surface,
        send: &mut dyn FnMut(&[u8]),
    ) {
        self.lit.resize(self.bindings.len(), None);
        for (binding, last) in self.bindings.iter().zip(self.lit.iter_mut()) {
            let MidiInput::Note { channel, note } = binding.input else {
                continue;
            };
            let Some(on) = binding.target.lit(state, surface) else {
                continue;
            };
            if *last != Some(on) {
                *last = Some(on);
                let velocity = match on {
                    true => 0x7F,
                    false => 0x00,
                };
                send(&[0x90 | (channel & 0x0F), note & 0x7F, velocity]);
            }
        }
    }
}

/// A port's name without the ALSA client:port numbers that change between plug-ins,
/// e.g. "DDJ-400:DDJ-400 MIDI 1 24:0" → "DDJ-400:DDJ-400 MIDI 1".
pub fn port_key(port: &str) -> &str {
    let trimmed = port.trim();
    match trimmed.rsplit_once(' ') {
        Some((rest, last))
            if last.split(':').count() == 2
                && last
                    .split(':')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) =>
        {
            rest.trim_end()
        }
        _ => trimmed,
    }
}

/// The mapping file for a port: its key, lowercased, with anything but letters and
/// digits as dashes.
fn file_name(port: &str) -> String {
    let mut name = String::new();
    for c in port_key(port).chars() {
        match c.is_ascii_alphanumeric() {
            true => name.push(c.to_ascii_lowercase()),
            false if !name.ends_with('-') => name.push('-'),
            false => {}
        }
    }
    format!("{}.toml", name.trim_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_and_targets_round_trip_through_text() {
        let inputs = [
            MidiInput::Note {
                channel: 0,
                note: 0x0B,
            },
            MidiInput::Cc {
                channel: 15,
                control: 0x13,
            },
            MidiInput::PitchBend { channel: 3 },
        ];
        for input in inputs {
            assert_eq!(input.to_string().parse::<MidiInput>(), Ok(input));
        }
        let mut targets: Vec<Target> = DECK_TARGETS
            .iter()
            .flat_map(|(_, t)| DeckId::ALL.map(|deck| Target::Deck(deck, *t)))
            .chain(GLOBAL_TARGETS.iter().map(|(_, t)| Target::Global(*t)))
            .collect();
        targets.push(Target::Deck(DeckId::B, DeckTarget::HotCue(7)));
        targets.push(Target::Deck(DeckId::A, DeckTarget::Pad(0)));
        targets.push(Target::Deck(DeckId::B, DeckTarget::Pad(7)));
        for mode in PadMode::ALL {
            targets.push(Target::Deck(DeckId::A, DeckTarget::PadMode(mode)));
        }
        targets.push(Target::Global(GlobalTarget::SamplerPad(0)));
        for target in targets {
            assert_eq!(target.to_string().parse::<Target>(), Ok(target), "{target}");
        }
        assert_eq!(
            "deck C play".parse::<Target>(),
            Ok(Target::Deck(DeckId::C, DeckTarget::Play))
        );
        assert!("deck E play".parse::<Target>().is_err());
        assert!("cc 17 1".parse::<MidiInput>().is_err());
    }

    /// Pressing a learned pad (note 1 0x40) through `learned`.
    fn press(learned: &mut Learned, surface: &mut Surface, note: u8, down: bool) -> Fired {
        let mut fired = Fired::default();
        let bytes = match down {
            true => [0x90, note, 127],
            false => [0x80, note, 0],
        };
        learned.on_message(
            &MidiMessage::parse(&bytes),
            surface,
            &mut |c| fired.commands.push(c),
            &mut |e| fired.events.push(e),
        );
        fired
    }

    #[derive(Default)]
    struct Fired {
        commands: Vec<Command>,
        events: Vec<UiEvent>,
    }

    #[test]
    fn swapped_pad_modes_are_learned_as_what_they_end_up_doing() {
        let mut learned = Learned::default();
        let mut surface = Surface {
            swap_sampler_stems: true,
            ..Surface::default()
        };
        let sampler = Target::Deck(DeckId::A, DeckTarget::PadMode(PadMode::Sampler));
        let input = MidiInput::Note {
            channel: 0,
            note: 0x11,
        };
        learned.bind(input, surface.learnable(sampler));
        let pressed = press(&mut learned, &mut surface, 0x11, true);
        assert_eq!(
            pressed.events,
            [UiEvent::PadMode(DeckId::A, PadMode::Sampler)]
        );
        // One learned before the swap follows it.
        learned.bind(input, sampler);
        let pressed = press(&mut learned, &mut surface, 0x11, true);
        assert_eq!(
            pressed.events,
            [UiEvent::PadMode(DeckId::A, PadMode::Stems)]
        );
    }

    #[test]
    fn learned_pads_follow_the_pad_mode() {
        let mut learned = Learned::default();
        let mut surface = Surface::default();
        let note = |note| MidiInput::Note { channel: 0, note };
        let a = |t| Target::Deck(DeckId::A, t);
        learned.bind(note(0x40), a(DeckTarget::Pad(5)));
        learned.bind(note(0x10), a(DeckTarget::PadMode(PadMode::Roll)));
        learned.bind(note(0x11), a(DeckTarget::PadMode(PadMode::Sampler)));
        let deck = |action| Command::deck(DeckId::A, action);

        let hot_cue = press(&mut learned, &mut surface, 0x40, true);
        assert_eq!(hot_cue.commands, [deck(DeckAction::HotCuePress(5))]);

        // The ROLL button switches the pads, and tells the screen.
        let mode = press(&mut learned, &mut surface, 0x10, true);
        assert_eq!(mode.events, [UiEvent::PadMode(DeckId::A, PadMode::Roll)]);
        assert_eq!(surface.pad_mode[0], PadMode::Roll);
        let roll = press(&mut learned, &mut surface, 0x40, true);
        assert_eq!(roll.commands, [deck(DeckAction::RollPress { beats: 2.0 })]);
        let roll = press(&mut learned, &mut surface, 0x40, false);
        assert_eq!(roll.commands, [deck(DeckAction::RollRelease)]);

        // The screen picked JUMP.
        surface.pad_mode[0] = PadMode::Jump;
        let jump = press(&mut learned, &mut surface, 0x40, true);
        assert_eq!(jump.commands, [deck(DeckAction::BeatJump { beats: 2.0 })]);

        // Sampler pads, and anything while DELETE is armed, go through the UI.
        press(&mut learned, &mut surface, 0x11, true);
        let sampler = press(&mut learned, &mut surface, 0x40, true);
        assert!(sampler.commands.is_empty());
        assert_eq!(
            sampler.events,
            [UiEvent::Pad {
                deck: DeckId::A,
                pad: 5,
                pressed: true
            }]
        );
        surface.pad_mode[0] = PadMode::HotCue;
        surface.pads_to_ui[0] = true;
        let armed = press(&mut learned, &mut surface, 0x40, true);
        assert!(armed.commands.is_empty() && armed.events.len() == 1);
    }

    #[test]
    fn a_touched_platter_scratches_and_an_untouched_one_nudges() {
        let mut learned = Learned::default();
        let mut surface = Surface::default();
        let b = |t| Target::Deck(DeckId::B, t);
        learned.bind(
            MidiInput::Cc {
                channel: 1,
                control: 0x06,
            },
            b(DeckTarget::Jog),
        );
        learned.bind(
            MidiInput::Note {
                channel: 1,
                note: 0x06,
            },
            b(DeckTarget::JogTouch),
        );
        let mut commands = Vec::new();
        let mut send = |bytes: &[u8], surface: &mut Surface, commands: &mut Vec<Command>| {
            learned.on_message(
                &MidiMessage::parse(bytes),
                surface,
                &mut |c| commands.push(c),
                &mut |_| {},
            );
        };
        send(&[0xB1, 0x06, 66], &mut surface, &mut commands);
        assert!(matches!(
            commands.as_slice(),
            [Command::Deck {
                deck: DeckId::B,
                action: DeckAction::Nudge { .. }
            }]
        ));
        commands.clear();
        send(&[0x91, 0x06, 127], &mut surface, &mut commands);
        send(&[0xB1, 0x06, 62], &mut surface, &mut commands);
        send(&[0x81, 0x06, 0], &mut surface, &mut commands);
        assert_eq!(commands.len(), 3, "{commands:?}");
        assert_eq!(
            commands[0],
            Command::deck(DeckId::B, DeckAction::ScratchStart)
        );
        assert!(matches!(
            commands[1],
            Command::Deck {
                deck: DeckId::B,
                action: DeckAction::ScratchMove { seconds }
            } if seconds < 0.0
        ));
        assert_eq!(
            commands[2],
            Command::deck(DeckId::B, DeckAction::ScratchEnd)
        );
    }

    #[test]
    fn relative_encoders_both_ways() {
        assert_eq!(relative_steps(1), 1);
        assert_eq!(relative_steps(127), -1);
        assert_eq!(relative_steps(65), 1);
        assert_eq!(relative_steps(63), -1);
        assert_eq!(relative_steps(3), 3);
        assert_eq!(relative_steps(64), 0);
    }

    #[test]
    fn learned_bindings_drive_the_engine_and_save() {
        let folder = std::env::temp_dir().join(format!("dj-learn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let port = "DDJ-400:DDJ-400 MIDI 1 24:0";
        let mut learned = Learned::load(&folder, port);
        assert!(learned.bindings.is_empty());
        let fader = MidiInput::Cc {
            channel: 0,
            control: 0x13,
        };
        let play = MidiInput::Note {
            channel: 0,
            note: 0x0B,
        };
        learned.bind(fader, Target::Deck(DeckId::A, DeckTarget::Fader));
        learned.bind(play, Target::Deck(DeckId::A, DeckTarget::Play));
        // Re-learning the fader onto another control moves it.
        learned.bind(
            MidiInput::Cc {
                channel: 0,
                control: 0x14,
            },
            Target::Deck(DeckId::A, DeckTarget::Fader),
        );
        assert_eq!(learned.bindings.len(), 2);
        learned.save().unwrap();

        // Plugged in again, on another ALSA port number.
        let mut again = Learned::load(&folder, "DDJ-400:DDJ-400 MIDI 1 28:0");
        assert_eq!(again.bindings, learned.bindings);
        let mut commands = Vec::new();
        let mut surface = Surface::default();
        let handled = again.on_message(
            &MidiMessage::parse(&[0xB0, 0x14, 127]),
            &mut surface,
            &mut |c| commands.push(c),
            &mut |_| {},
        );
        assert!(handled);
        assert_eq!(
            commands,
            [Command::channel(DeckId::A, ChannelControl::Fader(1.0))]
        );
        assert!(!again.on_message(
            &MidiMessage::parse(&[0xB0, 0x13, 0]),
            &mut surface,
            &mut |_| {},
            &mut |_| {}
        ));
        // The play LED follows the transport.
        let mut sent = Vec::new();
        let mut state = EngineSnapshot::default();
        again.update_feedback(&state, &surface, &mut |b| sent.push(b.to_vec()));
        state.decks[0].transport = Transport::Playing;
        again.update_feedback(&state, &surface, &mut |b| sent.push(b.to_vec()));
        again.update_feedback(&state, &surface, &mut |b| sent.push(b.to_vec()));
        assert_eq!(sent, [vec![0x90, 0x0B, 0], vec![0x90, 0x0B, 0x7F]]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn port_names_lose_their_numbers() {
        assert_eq!(
            port_key("DDJ-400:DDJ-400 MIDI 1 24:0"),
            "DDJ-400:DDJ-400 MIDI 1"
        );
        assert_eq!(port_key("Launchpad"), "Launchpad");
        assert_eq!(
            file_name("DDJ-400:DDJ-400 MIDI 1 24:0"),
            "ddj-400-ddj-400-midi-1.toml"
        );
    }

    #[test]
    fn a_jog_keeps_both_the_side_and_the_top_of_the_platter() {
        let mut learned = Learned::default();
        let jog = Target::Deck(DeckId::B, DeckTarget::Jog);
        let fader = Target::Deck(DeckId::B, DeckTarget::Fader);
        let cc = |control| MidiInput::Cc {
            channel: 1,
            control,
        };
        assert!(learned.bind(cc(0x22), jog));
        assert!(learned.bind(cc(0x21), jog));
        // The same one again changes nothing (so turning it doesn't rewrite the file).
        assert!(!learned.bind(cc(0x21), jog));
        assert_eq!(learned.bindings.len(), 2);
        // A control still drives one function: binding it elsewhere takes it off the jog.
        learned.bind(cc(0x22), fader);
        assert_eq!(
            learned.bindings,
            [
                Binding {
                    input: cc(0x21),
                    target: jog
                },
                Binding {
                    input: cc(0x22),
                    target: fader
                },
            ]
        );
    }

    #[test]
    fn levels_only_bind_to_knobs_and_faders() {
        let fader = Target::Deck(DeckId::A, DeckTarget::Fader);
        assert!(!fader.accepts(MidiInput::Note {
            channel: 0,
            note: 1
        }));
        assert!(fader.accepts(MidiInput::PitchBend { channel: 0 }));
        let jog = Target::Deck(DeckId::A, DeckTarget::Jog);
        assert!(!jog.accepts(MidiInput::PitchBend { channel: 0 }));
        assert!(
            Target::Deck(DeckId::A, DeckTarget::Play).accepts(MidiInput::Cc {
                channel: 0,
                control: 1
            })
        );
    }
}
