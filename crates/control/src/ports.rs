// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI ports through `midir`, and on Linux and Windows Bluetooth controllers. Not RT-safe.

use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

const CLIENT_NAME: &str = "dj";

#[derive(Debug, thiserror::Error)]
pub enum MidiError {
    #[error("cannot start MIDI: {0}")]
    Init(String),
    #[error("MIDI input port {0:?} not found")]
    NotFound(String),
    #[error("cannot connect to MIDI port {port:?}: {message}")]
    Connect { port: String, message: String },
}

/// Keeps the list of MIDI ports up to date while it lives. On macOS and iOS that list
/// changes only through the run loop of the thread that first started MIDI: without
/// this, made on the main thread (whose run loop always runs), a controller plugged in
/// or connected over Bluetooth after the app started is never seen. On Linux and
/// Windows it connects Bluetooth controllers used before when they are switched on.
pub struct PortWatch {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    _client: Option<MidiInput>,
    #[cfg(any(target_os = "linux", windows))]
    _reconnect: crate::ble::Reconnect,
}

impl PortWatch {
    /// Call on the main thread, before anything else uses MIDI.
    pub fn start() -> Self {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let watch = {
            let client = MidiInput::new(CLIENT_NAME);
            if let Err(err) = &client {
                tracing::warn!("controllers connected later won't be seen: {err}");
            }
            Self {
                _client: client.ok(),
            }
        };
        #[cfg(any(target_os = "linux", windows))]
        let watch = Self {
            _reconnect: crate::ble::Reconnect::start(),
        };
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux", windows)))]
        let watch = Self {};
        watch
    }
}

/// Names of the MIDI input and output ports: `(inputs, outputs)`.
pub fn port_names() -> Result<(Vec<String>, Vec<String>), MidiError> {
    let input = MidiInput::new(CLIENT_NAME).map_err(|e| MidiError::Init(e.to_string()))?;
    let output = MidiOutput::new(CLIENT_NAME).map_err(|e| MidiError::Init(e.to_string()))?;
    let inputs = input
        .ports()
        .iter()
        .filter_map(|p| input.port_name(p).ok())
        .collect();
    let outputs = output
        .ports()
        .iter()
        .filter_map(|p| output.port_name(p).ok())
        .collect();
    #[cfg(any(target_os = "linux", windows))]
    let (inputs, outputs) = {
        let (mut inputs, mut outputs): (Vec<String>, Vec<String>) = (inputs, outputs);
        let bluetooth = crate::ble::port_names();
        inputs.extend(bluetooth.iter().cloned());
        outputs.extend(bluetooth);
        (inputs, outputs)
    };
    Ok((inputs, outputs))
}

/// An open input port and, if one matches, the output port of the same device.
pub struct MidiPorts {
    name: String,
    link: Link,
}

enum Link {
    System {
        _input: MidiInputConnection<()>,
        output: Option<MidiOutputConnection>,
    },
    #[cfg(any(target_os = "linux", windows))]
    Bluetooth(crate::ble::BlePort),
}

impl MidiPorts {
    /// Open the input port named exactly `input_name`. `on_message` runs on `midir`'s
    /// thread with a timestamp in microseconds and the raw bytes.
    pub fn open<F>(input_name: &str, mut on_message: F) -> Result<Self, MidiError>
    where
        F: FnMut(u64, &[u8]) + Send + 'static,
    {
        #[cfg(any(target_os = "linux", windows))]
        if crate::ble::is_port_name(input_name) {
            return match crate::ble::open(input_name, on_message) {
                Some(Ok(port)) => Ok(Self {
                    name: input_name.to_string(),
                    link: Link::Bluetooth(port),
                }),
                Some(Err(message)) => Err(MidiError::Connect {
                    port: input_name.to_string(),
                    message,
                }),
                None => Err(MidiError::NotFound(input_name.to_string())),
            };
        }
        let mut input = MidiInput::new(CLIENT_NAME).map_err(|e| MidiError::Init(e.to_string()))?;
        // Receive everything, including SysEx, for the monitor.
        input.ignore(Ignore::None);
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).ok().as_deref() == Some(input_name))
            .ok_or_else(|| MidiError::NotFound(input_name.to_string()))?;
        let connection = input
            .connect(
                &port,
                "dj-in",
                move |stamp, bytes, _| on_message(stamp, bytes),
                (),
            )
            .map_err(|e| MidiError::Connect {
                port: input_name.to_string(),
                message: e.to_string(),
            })?;

        let output = match open_output(input_name) {
            Ok(output) => output,
            Err(err) => {
                tracing::warn!("no MIDI output for {input_name:?}, so no LEDs: {err}");
                None
            }
        };

        Ok(Self {
            name: input_name.to_string(),
            link: Link::System {
                _input: connection,
                output,
            },
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Send a message to the device. Errors are logged, not returned: a lost LED
    /// update shouldn't stop the controller.
    pub fn send(&mut self, bytes: &[u8]) {
        let sent = match &mut self.link {
            Link::System { output: None, .. } => Ok(()),
            Link::System {
                output: Some(output),
                ..
            } => output.send(bytes).map_err(|e| e.to_string()),
            #[cfg(any(target_os = "linux", windows))]
            Link::Bluetooth(port) => port.send(bytes).map_err(|e| e.to_string()),
        };
        if let Err(err) = sent {
            tracing::debug!("MIDI send to {:?} failed: {err}", self.name);
        }
    }
}

/// The output port belonging to the same device as `input_name`: the same name, or
/// failing that the same client name (the part before ':' on ALSA).
fn open_output(input_name: &str) -> Result<Option<MidiOutputConnection>, MidiError> {
    let output = MidiOutput::new(CLIENT_NAME).map_err(|e| MidiError::Init(e.to_string()))?;
    let device = input_name.split(':').next().unwrap_or(input_name);
    let ports = output.ports();
    let named = |p: &midir::MidiOutputPort| output.port_name(p).unwrap_or_default();
    let port = ports
        .iter()
        .find(|p| named(p) == input_name)
        .or_else(|| ports.iter().find(|p| named(p).starts_with(device)));
    let Some(port) = port else {
        return Ok(None);
    };
    let port = port.clone();
    let connection = output
        .connect(&port, "dj-out")
        .map_err(|e| MidiError::Connect {
            port: input_name.to_string(),
            message: e.to_string(),
        })?;
    Ok(Some(connection))
}
