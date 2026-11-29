// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tracklist of a recording: what was played and when, written next to the WAV as
//! `<name>.txt` (timestamps, ready to paste into a mix's description) and `<name>.cue`
//! (a CUE sheet, so players can skip between tracks). Both are rewritten whenever a
//! track is added, so a crash loses nothing.
//!
//! A recording longer than the 4 GB WAV limit goes on in `<name> part 2.wav`; the
//! times are from the start of the recording, as if it were one file.

use std::path::{Path, PathBuf};

use crate::recorder::clock;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Where it comes in, from the start of the recording.
    pub seconds: f64,
    pub title: String,
    pub artist: Option<String>,
}

pub struct Tracklist {
    /// The recording's (first) WAV file.
    wav: PathBuf,
    entries: Vec<Entry>,
}

impl Tracklist {
    pub fn new(wav: &Path) -> Self {
        Self {
            wav: wav.to_path_buf(),
            entries: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn text_path(&self) -> PathBuf {
        self.wav.with_extension("txt")
    }

    fn cue_path(&self) -> PathBuf {
        self.wav.with_extension("cue")
    }

    /// Add a track (in time order) and rewrite the files.
    pub fn add(&mut self, entry: Entry) -> std::io::Result<()> {
        let at = self
            .entries
            .iter()
            .position(|e| e.seconds > entry.seconds)
            .unwrap_or(self.entries.len());
        self.entries.insert(at, entry);
        std::fs::write(self.text_path(), self.text())?;
        std::fs::write(self.cue_path(), self.cue())
    }

    /// One line per track: `1. 0:00 Artist – Title`.
    pub fn text(&self) -> String {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, e)| format!("{}. {} {}\n", i + 1, clock(e.seconds), name(e)))
            .collect()
    }

    pub fn cue(&self) -> String {
        let file = self
            .wav
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = self
            .wav
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut cue = format!(
            "TITLE \"{}\"\nFILE \"{}\" WAVE\n",
            quoted(&stem),
            quoted(&file)
        );
        for (i, e) in self.entries.iter().enumerate() {
            cue.push_str(&format!("  TRACK {:02} AUDIO\n", i + 1));
            cue.push_str(&format!("    TITLE \"{}\"\n", quoted(&e.title)));
            if let Some(artist) = artist(e) {
                cue.push_str(&format!("    PERFORMER \"{}\"\n", quoted(artist)));
            }
            // The first track must start at the very beginning.
            let seconds = match i {
                0 => 0.0,
                _ => e.seconds,
            };
            cue.push_str(&format!("    INDEX 01 {}\n", cue_time(seconds)));
        }
        cue
    }
}

fn artist(entry: &Entry) -> Option<&str> {
    entry
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
}

fn name(entry: &Entry) -> String {
    match artist(entry) {
        Some(artist) => format!("{artist} – {}", entry.title),
        None => entry.title.clone(),
    }
}

/// CUE sheets can't escape quotes.
fn quoted(text: &str) -> String {
    text.replace('"', "'")
}

/// `mm:ss:ff`, with 75 frames a second (minutes go past 99 if need be).
fn cue_time(seconds: f64) -> String {
    let frames = (seconds.max(0.0) * 75.0).round() as u64;
    let (m, s, f) = (frames / 75 / 60, frames / 75 % 60, frames % 75);
    format!("{m:02}:{s:02}:{f:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(seconds: f64, title: &str, artist: Option<&str>) -> Entry {
        Entry {
            seconds,
            title: title.into(),
            artist: artist.map(Into::into),
        }
    }

    #[test]
    fn writes_text_and_cue_in_time_order() {
        let folder = std::env::temp_dir().join(format!("dj-tracklist-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let wav = folder.join("set.wav");
        let mut list = Tracklist::new(&wav);
        list.add(entry(4.0, "Opener", Some("Someone"))).unwrap();
        list.add(entry(3725.5, "Closer \"VIP\"", None)).unwrap();
        // Came in earlier but counted as played later.
        list.add(entry(200.0, "Middle", Some("  "))).unwrap();
        let text = std::fs::read_to_string(folder.join("set.txt")).unwrap();
        assert_eq!(
            text,
            "1. 0:04 Someone – Opener\n2. 3:20 Middle\n3. 1:02:05 Closer \"VIP\"\n"
        );
        let cue = std::fs::read_to_string(folder.join("set.cue")).unwrap();
        assert!(cue.starts_with("TITLE \"set\"\nFILE \"set.wav\" WAVE\n"));
        assert!(cue.contains("TRACK 01 AUDIO\n    TITLE \"Opener\"\n    PERFORMER \"Someone\"\n    INDEX 01 00:00:00\n"));
        assert!(
            cue.contains("TRACK 03 AUDIO\n    TITLE \"Closer 'VIP'\"\n    INDEX 01 62:05:38\n")
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
