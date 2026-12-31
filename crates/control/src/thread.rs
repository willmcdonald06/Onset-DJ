// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The control thread: connects to a controller, maps its messages to engine commands
//! and keeps its LEDs in sync with the engine. Not RT-safe.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dj_engine::EngineHandle;

use dj_engine::DeckId;

use crate::learn::{DeckTarget, Learned, MidiInput, PadMode, Surface, Target, port_key};
use crate::preset::Preset;
use crate::route::{BuiltIn, Route, route};
use crate::{
    Mapping, MidiMessage, MidiPorts, PortWatch, RawMessage, UiEvent, is_timing, mapping_for_port,
    port_names,
};

/// How often to look for a controller (when none is connected) or check that the
/// connected one is still there.
const SCAN_INTERVAL: Duration = Duration::from_secs(2);
/// How often LEDs are refreshed from the engine state.
const FEEDBACK_INTERVAL: Duration = Duration::from_millis(15);
/// Longest wait for a MIDI message before doing periodic work.
const POLL_INTERVAL: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlSettings {
    /// Use only MIDI input ports whose name contains this (case-insensitive). `None`
    /// picks the first port with a known mapping.
    pub port: Option<String>,
    /// Folder of learned mappings; `None` turns MIDI learn off.
    pub mappings: Option<PathBuf>,
}

/// What the UI asks of the control thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlRequest {
    /// Bind the next control moved on the controller to `target`.
    Learn(Target),
    CancelLearn,
    /// Keep a list of the Bluetooth controllers nearby ([`UiEvent::Bluetooth`]), or stop.
    /// Only on Linux and Windows, like the next two: elsewhere the system has its own.
    BluetoothList(bool),
    /// Connect one from the list, by its id, and use it rather than any other controller.
    BluetoothConnect(String),
    /// Disconnect one from the list, and don't reconnect it by itself any more.
    BluetoothDisconnect(String),
    /// Forget every learned control for the connected controller.
    ClearLearned,
    /// Whether the controller's sampler buttons and pads do stems, and the other way
    /// round.
    SwapSamplerStems(bool),
    /// A deck's pads changed on screen: their mode, and whether the UI wants pad
    /// presses itself (see [`Surface::pads_to_ui`]).
    Pads {
        deck: DeckId,
        mode: PadMode,
        to_ui: bool,
    },
}

/// Handle to the control thread. Dropping it switches the controller's LEDs off and
/// stops the thread.
pub struct Controller {
    stop: Arc<AtomicBool>,
    requests: mpsc::Sender<ControlRequest>,
    thread: Option<JoinHandle<()>>,
    _ports: PortWatch,
}

impl Controller {
    /// Start the control thread. UI events (browsing, loading) go to `ui`. Call on the
    /// main thread: see [`PortWatch`].
    pub fn spawn(
        engine: EngineHandle,
        settings: ControlSettings,
        ui: mpsc::Sender<UiEvent>,
    ) -> std::io::Result<Self> {
        #[cfg(any(target_os = "linux", windows))]
        crate::ble::remember_in(
            settings
                .mappings
                .as_ref()
                .and_then(|folder| Some(folder.parent()?.join("bluetooth.toml"))),
        );
        let ports = PortWatch::start();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let (requests, inbox) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("control".into())
            .spawn(move || run(engine, settings, ui, inbox, thread_stop))?;
        Ok(Self {
            stop,
            requests,
            thread: Some(thread),
            _ports: ports,
        })
    }

    /// For sending MIDI learn requests to the control thread.
    pub fn requests(&self) -> mpsc::Sender<ControlRequest> {
        self.requests.clone()
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Incoming {
    timestamp_us: u64,
    bytes: Vec<u8>,
}

struct Active {
    ports: MidiPorts,
    /// The built-in mapping for this controller, if there is one.
    mapping: Option<Box<dyn Mapping>>,
    /// Or the file describing it.
    preset: Option<Preset>,
    /// Learned controls, checked before the built-in mapping.
    learned: Learned,
}

impl Active {
    fn name(&self) -> String {
        match (&self.mapping, &self.preset) {
            (Some(mapping), _) => mapping.name().to_string(),
            (None, Some(preset)) => preset.name().to_string(),
            (None, None) => port_key(self.ports.name()).to_string(),
        }
    }

    /// What the built-in mapping says about `input`.
    fn built_in(&self, input: MidiInput) -> BuiltIn {
        let preset = self.preset.as_ref();
        let mapping = self.mapping.as_ref();
        BuiltIn {
            target: preset.and_then(|p| p.target(input)),
            low_bits_of: preset
                .and_then(|p| p.low_bits_of(input))
                .or_else(|| mapping.and_then(|m| m.low_bits_of(input))),
        }
    }

    fn connected_event(&self) -> UiEvent {
        UiEvent::Connected {
            name: self.name(),
            built_in: self.mapping.is_some() || self.preset.is_some(),
            learned: self.learned.bindings.len(),
        }
    }
}

fn run(
    mut engine: EngineHandle,
    settings: ControlSettings,
    ui: mpsc::Sender<UiEvent>,
    requests: mpsc::Receiver<ControlRequest>,
    stop: Arc<AtomicBool>,
) {
    // A control waiting to be learned.
    let mut learning: Option<Target> = None;
    let mut surface = Surface::default();
    let (sender, inbox) = mpsc::channel::<Incoming>();
    let mut active: Option<Active> = None;
    let mut next_scan = Instant::now();
    let mut last_feedback = Instant::now();
    let mut warned_unmapped = false;
    #[cfg(any(target_os = "linux", windows))]
    let mut picker: Option<crate::ble::Picker> = None;
    // The port of a controller the user picked, to be used rather than any other.
    let (chose, chosen) = mpsc::channel::<String>();
    let mut preferred: Option<String> = None;
    #[cfg(not(any(target_os = "linux", windows)))]
    drop(chose);

    while !stop.load(Ordering::Relaxed) {
        if let Some(port) = chosen.try_iter().last() {
            if active.as_ref().is_some_and(|a| a.ports.name() != port) {
                if let Some(other) = active.take() {
                    say_goodbye(other);
                    let _ = ui.send(UiEvent::Disconnected);
                }
            }
            preferred = Some(port);
            next_scan = Instant::now();
        }
        let now = Instant::now();
        if now >= next_scan {
            next_scan = now + SCAN_INTERVAL;
            let was = active.is_some();
            active = match active.take() {
                Some(current) => check_still_present(current),
                None => connect(
                    &settings,
                    preferred.as_deref(),
                    &sender,
                    &mut warned_unmapped,
                ),
            };
            match (&active, was) {
                (Some(now), false) => {
                    let _ = ui.send(now.connected_event());
                }
                (None, true) => {
                    let _ = ui.send(UiEvent::Disconnected);
                }
                _ => {}
            }
        }

        for request in requests.try_iter() {
            match request {
                ControlRequest::Learn(target) => learning = Some(target),
                ControlRequest::SwapSamplerStems(on) => surface.swap_sampler_stems = on,
                ControlRequest::CancelLearn => learning = None,
                #[cfg(any(target_os = "linux", windows))]
                ControlRequest::BluetoothList(open) => {
                    picker = open.then(|| {
                        let ui = ui.clone();
                        let chose = chose.clone();
                        crate::ble::Picker::open(move |news| {
                            if let crate::BluetoothNews::Connected { port, .. } = &news {
                                let _ = chose.send(port.clone());
                            }
                            let _ = ui.send(UiEvent::Bluetooth(news));
                        })
                    });
                }
                #[cfg(any(target_os = "linux", windows))]
                ControlRequest::BluetoothConnect(id) => {
                    if let Some(picker) = &picker {
                        picker.connect(id);
                    }
                }
                #[cfg(any(target_os = "linux", windows))]
                ControlRequest::BluetoothDisconnect(id) => {
                    if let Some(picker) = &picker {
                        picker.disconnect(id);
                    }
                }
                #[cfg(not(any(target_os = "linux", windows)))]
                ControlRequest::BluetoothList(_)
                | ControlRequest::BluetoothConnect(_)
                | ControlRequest::BluetoothDisconnect(_) => {}
                ControlRequest::Pads { deck, mode, to_ui } => {
                    surface.pad_mode[deck.index()] = mode;
                    surface.pads_to_ui[deck.index()] = to_ui;
                }
                ControlRequest::ClearLearned => {
                    if let Some(active) = active.as_mut() {
                        active.learned.clear();
                        if let Err(err) = active.learned.save() {
                            tracing::warn!("can't save the learned mapping: {err}");
                        }
                        let _ = ui.send(UiEvent::LearnCleared);
                        let _ = ui.send(active.connected_event());
                    }
                }
            }
        }

        match inbox.recv_timeout(POLL_INTERVAL) {
            Ok(first) => {
                if let Some(active) = active.as_mut() {
                    // Handle everything that is waiting, not just one message.
                    for message in std::iter::once(first).chain(inbox.try_iter()) {
                        if let Some(target) = learning {
                            if learn(active, target, &surface, &message.bytes, &ui) {
                                learning = None;
                            }
                            // While learning, the controller does nothing else.
                            continue;
                        }
                        let raw = RawMessage {
                            timestamp_us: message.timestamp_us,
                            bytes: &message.bytes,
                        };
                        let mut emit = |command| {
                            if let Err(err) = engine.send(command) {
                                tracing::warn!("{err}");
                            }
                        };
                        // The UI may be gone during shutdown; nothing to do then.
                        let mut to_ui = |event| {
                            let _ = ui.send(event);
                        };
                        let parsed = MidiMessage::parse(raw.bytes);
                        let route = match MidiInput::from_message(&parsed) {
                            Some((input, ..)) => {
                                route(&active.learned, input, active.built_in(input))
                            }
                            None => Route::BuiltIn,
                        };
                        match route {
                            Route::Learned => {
                                active.learned.on_message(
                                    &parsed,
                                    &mut surface,
                                    &mut emit,
                                    &mut to_ui,
                                );
                                continue;
                            }
                            Route::Drop => continue,
                            Route::BuiltIn => {}
                        }
                        if let Some(preset) = active.preset.as_mut() {
                            let now = Instant::now();
                            preset.on_message(&parsed, now, &mut surface, &mut emit, &mut to_ui);
                        }
                        if let Some(mapping) = active.mapping.as_mut() {
                            mapping.on_message(raw, &mut emit, &mut to_ui);
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // We hold a sender ourselves, so this can't happen; stop if it does.
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if let Some(active) = active.as_mut() {
            let now = Instant::now();
            if now.duration_since(last_feedback) >= FEEDBACK_INTERVAL {
                last_feedback = now;
                let state = engine.snapshot();
                let Active {
                    ports,
                    mapping,
                    preset,
                    learned,
                } = active;
                if let Some(preset) = preset {
                    preset.update_feedback(&state, &surface, &mut |bytes| ports.send(bytes));
                }
                if let Some(mapping) = mapping.as_mut() {
                    mapping.update_feedback(&state, now, &mut |bytes| ports.send(bytes));
                }
                learned.update_feedback(&state, &surface, &mut |bytes| ports.send(bytes));
            }
        }
    }

    if let Some(active) = active {
        say_goodbye(active);
    }
}

/// Switch a controller's LEDs off and let it go.
fn say_goodbye(mut active: Active) {
    let name = active.name();
    let Active {
        ports,
        mapping,
        preset,
        ..
    } = &mut active;
    if let Some(mapping) = mapping {
        mapping.on_disconnect(&mut |bytes| ports.send(bytes));
    }
    if let Some(preset) = preset {
        preset.on_disconnect(&mut |bytes| ports.send(bytes));
    }
    tracing::info!("disconnected from {name}");
}

/// Try to bind the control that sent `bytes` to `target`. Returns whether learning is
/// done. Releases, clocks and other messages are ignored: they don't pick a control.
fn learn(
    active: &mut Active,
    target: Target,
    surface: &Surface,
    bytes: &[u8],
    ui: &mpsc::Sender<UiEvent>,
) -> bool {
    if is_timing(bytes) {
        return false;
    }
    let message = MidiMessage::parse(bytes);
    if matches!(message, MidiMessage::NoteOff { .. }) {
        return false;
    }
    let Some((input, _, _)) = MidiInput::from_message(&message) else {
        return false;
    };
    // The half of a precise control that reads its whole range.
    let input = active.built_in(input).low_bits_of.unwrap_or(input);
    // A touch-sensitive platter sends its touch note before it turns: that note is
    // the jog's touch sensor. Keep waiting for the turn.
    if let (Target::Deck(deck, DeckTarget::Jog), MidiInput::Note { .. }) = (target, input) {
        let touch = Target::Deck(deck, DeckTarget::JogTouch);
        if active.learned.bind(input, touch) {
            save_learned(active, input, touch, ui);
        }
        return false;
    }
    if !target.accepts(input) {
        let _ = ui.send(UiEvent::LearnRefused { input, target });
        return false;
    }
    if active.learned.bind(input, surface.learnable(target)) {
        save_learned(active, input, target, ui);
    }
    // A platter sends one CC turned by its side and another turned by its top: keep
    // learning until another control is picked, so both can be.
    !target.takes_many_inputs()
}

fn save_learned(active: &Active, input: MidiInput, target: Target, ui: &mpsc::Sender<UiEvent>) {
    match active.learned.save() {
        Ok(()) => tracing::info!("learned {input} → {target}"),
        Err(err) => tracing::warn!("can't save the learned mapping: {err}"),
    }
    let _ = ui.send(UiEvent::Learned { input, target });
    let _ = ui.send(active.connected_event());
}

/// Ports that are never a controller.
fn is_system_port(name: &str) -> bool {
    let name = name.to_lowercase();
    name.contains("midi through") || name.contains("rtmidi")
}

/// Find a controller with a mapping and connect to it.
fn connect(
    settings: &ControlSettings,
    preferred: Option<&str>,
    sender: &mpsc::Sender<Incoming>,
    warned_unmapped: &mut bool,
) -> Option<Active> {
    let (inputs, _) = match port_names() {
        Ok(names) => names,
        Err(err) => {
            if !*warned_unmapped {
                tracing::warn!("{err}");
                *warned_unmapped = true;
            }
            return None;
        }
    };
    let wanted = settings.port.as_ref().map(|p| p.to_lowercase());
    let preferred = preferred.filter(|p| inputs.iter().any(|name| name == p));
    let candidates: Vec<String> = inputs
        .into_iter()
        .filter(|name| match &wanted {
            _ if preferred.is_some() => preferred == Some(name),
            Some(wanted) => name.to_lowercase().contains(wanted),
            None => !is_system_port(name),
        })
        .collect();
    let learned_for = |name: &str| match &settings.mappings {
        Some(folder) => Learned::load(folder, name),
        None => Learned::default(),
    };
    // First a controller we know (built in or learned), else any controller, so it
    // can be learned.
    let known = candidates.iter().find_map(|name| {
        let mapping = mapping_for_port(name);
        let learned = learned_for(name);
        let preset = Preset::for_port(name).is_some();
        match mapping.is_some() || preset || !learned.bindings.is_empty() {
            true => Some((name.clone(), mapping, learned)),
            false => None,
        }
    });
    let chosen = known.or_else(|| match settings.mappings {
        Some(_) => candidates
            .first()
            .map(|name| (name.clone(), None, learned_for(name))),
        None => None,
    });
    let Some((name, mut mapping, learned)) = chosen else {
        if wanted.is_some() && !*warned_unmapped {
            tracing::warn!("no usable MIDI port matches {wanted:?}; try --list-midi");
            *warned_unmapped = true;
        }
        return None;
    };
    let sender = sender.clone();
    let opened = MidiPorts::open(&name, move |timestamp_us, bytes| {
        let _ = sender.send(Incoming {
            timestamp_us,
            bytes: bytes.to_vec(),
        });
    });
    match opened {
        Ok(mut ports) => {
            if let Some(mapping) = mapping.as_mut() {
                mapping.on_connect(&mut |bytes| ports.send(bytes));
            }
            let preset = Preset::for_port(&name);
            if let Some(preset) = &preset {
                preset.on_connect(&mut |bytes| ports.send(bytes));
            }
            let active = Active {
                ports,
                mapping,
                preset,
                learned,
            };
            tracing::info!(
                "connected to {} on {name:?} ({} learned controls)",
                active.name(),
                active.learned.bindings.len()
            );
            Some(active)
        }
        Err(err) => {
            tracing::warn!("{err}");
            None
        }
    }
}

/// Drop the connection if its port has gone (the controller was unplugged).
fn check_still_present(active: Active) -> Option<Active> {
    match port_names() {
        Ok((inputs, _)) if !inputs.iter().any(|n| n == active.ports.name()) => {
            tracing::warn!("{} disconnected", active.name());
            None
        }
        _ => Some(active),
    }
}
