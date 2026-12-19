// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is on the decks and how the mixer is set, saved as it changes, so that it can be
//! put back after a crash or a power cut. Quitting normally removes the file, and so
//! does reading it: a track that crashes the app can't do so on every start.
//!
//! Not RT-safe.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

use dj_engine::{
    ChannelControl, Command, DECKS, DeckAction, DeckId, EngineSnapshot, MasterControl, TempoRange,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub main_level: f32,
    pub crossfader: f32,
    /// By deck, A to D.
    pub channels: Vec<Channel>,
    pub decks: Vec<Deck>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub trim: f32,
    /// Low, mid, high.
    pub eq: [f32; 3],
    pub filter: f32,
    pub fader: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Deck {
    pub deck: usize,
    pub path: PathBuf,
    /// The playhead.
    pub seconds: f64,
    /// Playback rate; 1 is the track's own speed.
    pub rate: f32,
    pub tempo_range: u32,
    pub key_lock: bool,
}

const RANGES: [(u32, TempoRange); 3] = [
    (8, TempoRange::Percent8),
    (16, TempoRange::Percent16),
    (50, TempoRange::Percent50),
];

impl Session {
    /// What `state` shows, with `paths` on the decks.
    pub fn new(state: &EngineSnapshot, paths: [Option<&Path>; DECKS]) -> Self {
        let decks = DeckId::ALL
            .into_iter()
            .zip(paths)
            .filter(|(deck, _)| state.deck(*deck).track.is_some())
            .filter_map(|(deck, path)| {
                let d = state.deck(deck);
                let range = RANGES.iter().find(|(_, r)| *r == d.tempo_range);
                Some(Deck {
                    deck: deck.index(),
                    path: path?.to_path_buf(),
                    seconds: d.position as f64 / f64::from(state.sample_rate),
                    rate: d.tempo_rate,
                    tempo_range: range.map_or(8, |(percent, _)| *percent),
                    key_lock: d.key_lock,
                })
            })
            .collect();
        Self {
            main_level: state.master.main_level,
            crossfader: state.master.crossfader,
            channels: state
                .channels
                .iter()
                .map(|c| Channel {
                    trim: c.trim,
                    eq: c.eq,
                    filter: c.filter,
                    fader: c.fader,
                })
                .collect(),
            decks,
        }
    }

    /// The commands that set the mixer.
    pub fn mixer_commands(&self) -> Vec<Command> {
        let mut out = vec![
            Command::Master(MasterControl::MainLevel(self.main_level)),
            Command::Master(MasterControl::Crossfader(self.crossfader)),
        ];
        for (deck, c) in DeckId::ALL.into_iter().zip(&self.channels) {
            let controls = [
                ChannelControl::Trim(c.trim),
                ChannelControl::EqLow(c.eq[0]),
                ChannelControl::EqMid(c.eq[1]),
                ChannelControl::EqHigh(c.eq[2]),
                ChannelControl::Filter(c.filter),
                ChannelControl::Fader(c.fader),
            ];
            out.extend(controls.map(|control| Command::channel(deck, control)));
        }
        out
    }
}

impl Deck {
    /// The commands that put the deck back, once its track is loaded.
    pub fn commands(&self, deck: DeckId, sample_rate: u32) -> Vec<Command> {
        let range = RANGES
            .iter()
            .find(|(percent, _)| *percent == self.tempo_range)
            .map_or(TempoRange::default(), |(_, range)| *range);
        let frame = self.seconds * f64::from(sample_rate);
        [
            DeckAction::SetTempoRange(range),
            DeckAction::SetTempo {
                fader: (self.rate - 1.0) / range.fraction(),
            },
            DeckAction::SetKeyLock(self.key_lock),
            DeckAction::JumpTo { frame },
        ]
        .map(|action| Command::deck(deck, action))
        .to_vec()
    }
}

/// The file a session is kept in.
pub struct SessionFile {
    path: PathBuf,
    /// Held while the app runs, so that a second copy of it leaves the file alone.
    _lock: File,
}

impl SessionFile {
    /// `None` if another copy of the app uses it, or it can't be made.
    pub fn open(path: &Path) -> Option<Self> {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let lock = File::create(path.with_extension("lock"))
            .inspect_err(|err| tracing::warn!("no session saving: {err}"))
            .ok()?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                tracing::info!("another copy of the app is running: not saving the session");
                return None;
            }
            // Some file systems have no locks. Then there's nothing to check.
            Err(TryLockError::Error(_)) => {}
        }
        Some(Self {
            path: path.to_path_buf(),
            _lock: lock,
        })
    }

    /// The session left by a run that didn't end well, if any. It's gone from the disk
    /// after this.
    pub fn take(&self) -> Option<Session> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        self.clear();
        let mut session: Session = toml::from_str(&text)
            .inspect_err(|err| tracing::warn!("{}: {err}", self.path.display()))
            .ok()?;
        session
            .decks
            .retain(|d| d.deck < DECKS && d.seconds.is_finite() && d.rate.is_finite());
        for deck in &mut session.decks {
            deck.path = dj_platform::relocate(std::mem::take(&mut deck.path));
        }
        (!session.decks.is_empty()).then_some(session)
    }

    pub fn save(&self, session: &Session) {
        let part = self.path.with_extension("part");
        let saved = toml::to_string(session)
            .map_err(|e| e.to_string())
            .and_then(|text| std::fs::write(&part, text).map_err(|e| e.to_string()))
            .and_then(|()| std::fs::rename(&part, &self.path).map_err(|e| e.to_string()));
        if let Err(err) = saved {
            tracing::warn!("saving the session: {err}");
        }
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dj_engine::TrackId;

    fn playing() -> EngineSnapshot {
        let mut state = EngineSnapshot::default();
        state.decks[1].track = Some(TrackId(4));
        state.decks[1].position = 96_000;
        state.decks[1].tempo_rate = 1.04;
        state.decks[1].tempo_range = TempoRange::Percent16;
        state.channels[1].fader = 0.25;
        state
    }

    #[test]
    fn comes_back_once_after_a_crash() {
        let folder = std::env::temp_dir().join(format!("onset-session-{}", std::process::id()));
        let path = folder.join("session.toml");
        let file = SessionFile::open(&path).unwrap();
        assert!(file.take().is_none());
        let track = Path::new("/m/a \"b\".mp3");
        let session = Session::new(&playing(), [None, Some(track), None, None]);
        file.save(&session);
        // A second copy of the app keeps away.
        assert!(SessionFile::open(&path).is_none());
        // The crash: the lock goes with the process.
        drop(file);
        let file = SessionFile::open(&path).unwrap();
        assert_eq!(file.take(), Some(session));
        assert!(file.take().is_none());
        // Damage is ignored.
        std::fs::write(&path, "decks = 5").unwrap();
        assert!(file.take().is_none());
        drop(file);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn puts_the_deck_and_mixer_back() {
        let track = Path::new("/m/a.mp3");
        let session = Session::new(&playing(), [Some(track), Some(track), None, None]);
        // Deck A holds nothing, whatever its path says.
        assert_eq!(session.decks.len(), 1);
        let commands = session.decks[0].commands(DeckId::B, 44_100);
        assert!(commands.contains(&Command::deck(
            DeckId::B,
            DeckAction::JumpTo { frame: 88_200.0 }
        )));
        let fader = commands.iter().find_map(|c| match c {
            Command::Deck {
                action: DeckAction::SetTempo { fader },
                ..
            } => Some(*fader),
            _ => None,
        });
        assert!((fader.unwrap() - 0.25).abs() < 1e-4);
        assert!(
            session
                .mixer_commands()
                .contains(&Command::channel(DeckId::B, ChannelControl::Fader(0.25)))
        );
    }
}
