// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The audio session, which on iOS says what an app's sound is for and where it goes.
//! `cpal` leaves it alone, and as it comes the silent switch mutes it, the background ends
//! it, and whatever was plugged in last has the sound.
//!
//! Does nothing elsewhere. Not RT-safe.

use crate::AudioError;

/// The one output that can be asked for by name on iOS. The rest is the system's choice.
pub const SPEAKERS: &str = "Built-in speakers";

/// Where the system sends the sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub name: String,
    pub channels: usize,
}

/// Make the session one for playing music, and the device's. Called before a stream is
/// opened: a call takes the session away, and this is what gets it back. Fails while the
/// system won't give it up.
#[cfg(target_os = "ios")]
pub fn activate(settings: &crate::AudioSettings) -> Result<(), AudioError> {
    use objc2_avf_audio::{
        AVAudioSession, AVAudioSessionCategoryOptions, AVAudioSessionCategoryPlayAndRecord,
        AVAudioSessionCategoryPlayback, AVAudioSessionPortOverride,
    };

    let refused = |err: objc2::rc::Retained<objc2_foundation::NSError>| {
        AudioError::Session(err.localizedDescription().to_string())
    };
    let unknown = || AudioError::Session("no such audio category".to_string());
    let speakers = settings.device.as_deref() == Some(SPEAKERS);
    // SAFETY: plain calls on the app's one session, which lives as long as the app.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        let playback = AVAudioSessionCategoryPlayback.ok_or_else(unknown)?;
        let both = AVAudioSessionCategoryPlayAndRecord.ok_or_else(unknown)?;
        // Streams take a change of category for the end of them, so only when it's another.
        let category = session.category();
        let overridable = category.isEqualToString(both);
        let keep = category.isEqualToString(playback) || (speakers && overridable);
        if !keep {
            session.setCategory_error(playback).map_err(refused)?;
        }
        // Wishes: the hardware has the last word, and the stream is converted to it.
        let rate = f64::from(settings.sample_rate);
        if let Err(err) = session.setPreferredSampleRate_error(rate) {
            tracing::info!("sample rate: {}", err.localizedDescription());
        }
        if let Some(frames) = settings.buffer_frames {
            let seconds = f64::from(frames) / rate;
            if let Err(err) = session.setPreferredIOBufferDuration_error(seconds) {
                tracing::info!("buffer: {}", err.localizedDescription());
            }
        }
        session.setActive_error(true).map_err(refused)?;
        if speakers && route().is_none_or(|route| route.name != SPEAKERS) {
            // Only this category can be sent there. Nothing is recorded: streams have no
            // input.
            if !overridable {
                let options = AVAudioSessionCategoryOptions::DefaultToSpeaker
                    | AVAudioSessionCategoryOptions::OverrideMutedMicrophoneInterruption;
                session
                    .setCategory_withOptions_error(both, options)
                    .map_err(refused)?;
            }
            // Lasts until something is plugged in or out, which the watchdog looks for.
            session
                .overrideOutputAudioPort_error(AVAudioSessionPortOverride::Speaker)
                .map_err(refused)?;
        }
        // Two at first, even where there are headphone outputs.
        let channels = session.maximumOutputNumberOfChannels().min(4);
        if let Err(err) = session.setPreferredOutputNumberOfChannels_error(channels) {
            tracing::info!("{channels} outputs: {}", err.localizedDescription());
        }
        tracing::info!(
            "audio session: {:?}, {} Hz, {:.1} ms buffer, {:.1} ms latency",
            route(),
            session.sampleRate(),
            session.IOBufferDuration() * 1000.0,
            session.outputLatency() * 1000.0,
        );
    }
    Ok(())
}

#[cfg(not(target_os = "ios"))]
pub fn activate(_settings: &crate::AudioSettings) -> Result<(), AudioError> {
    Ok(())
}

/// `None` in between, and where devices are opened by name.
#[cfg(target_os = "ios")]
pub fn route() -> Option<Route> {
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionPortBuiltInSpeaker};

    // SAFETY: plain calls on the app's one session and what it returns.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        let port = session.currentRoute().outputs().firstObject()?;
        let speakers =
            AVAudioSessionPortBuiltInSpeaker.is_some_and(|s| port.portType().isEqualToString(s));
        let name = match speakers {
            true => SPEAKERS.to_string(),
            false => port.portName().to_string(),
        };
        Some(Route {
            name,
            channels: usize::try_from(session.outputNumberOfChannels()).unwrap_or(0),
        })
    }
}

#[cfg(not(target_os = "ios"))]
pub fn route() -> Option<Route> {
    None
}
