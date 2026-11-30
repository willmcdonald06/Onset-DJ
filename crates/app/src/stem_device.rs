// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which graphics cards can be trusted with separating stems. Drivers have bugs, so a
//! card is only used once it has given the CPU's result, and faster. What came of that is
//! kept in a file, by card and driver, so it's done once.
//!
//! Not RT-safe.

use std::path::{Path, PathBuf};

use dj_separate::Card;
use serde::{Deserialize, Serialize};

/// Raised when the shaders change, so that cards are tried again.
const SHADERS: u32 = 1;
/// How far a card's result may be from the CPU's, as energy against the stems'. Rounding
/// alone is about −120.
pub const MAX_DIFFERENCE_DB: f32 = -60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Written before trying a card: found later, the try took the app down.
    Trying,
    Good,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    card: String,
    driver: String,
    shaders: u32,
    verdict: Verdict,
    note: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entries {
    cards: Vec<Entry>,
}

pub struct Verdicts {
    path: PathBuf,
}

impl Verdicts {
    pub fn new() -> Self {
        Self::at(&dj_platform::data_dir().join("graphics-cards.toml"))
    }

    fn at(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }

    fn read(&self) -> Entries {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        toml::from_str(&text).unwrap_or_default()
    }

    /// What is known of `card` with its present driver.
    pub fn get(&self, card: &Card) -> Option<Verdict> {
        self.read()
            .cards
            .iter()
            .find(|e| e.card == card.name && e.driver == card.driver && e.shaders == SHADERS)
            .map(|e| e.verdict)
    }

    pub fn forget(&self, card: &Card) {
        let mut entries = self.read();
        entries.cards.retain(|e| e.card != card.name);
        self.write(&entries);
    }

    /// Returns whether it could be saved.
    pub fn set(&self, card: &Card, verdict: Verdict, note: &str) -> bool {
        let mut entries = self.read();
        entries.cards.retain(|e| e.card != card.name);
        entries.cards.push(Entry {
            card: card.name.clone(),
            driver: card.driver.clone(),
            shaders: SHADERS,
            verdict,
            note: note.to_string(),
        });
        self.write(&entries)
    }

    fn write(&self, entries: &Entries) -> bool {
        let text = toml::to_string(entries).map_err(|e| e.to_string());
        let part = self.path.with_extension("part");
        let saved = text.and_then(|text| {
            if let Some(folder) = self.path.parent() {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            std::fs::write(&part, text).map_err(|e| e.to_string())?;
            std::fs::rename(&part, &self.path).map_err(|e| e.to_string())
        });
        if let Err(err) = &saved {
            tracing::warn!("{}: {err}", self.path.display());
        }
        saved.is_ok()
    }
}

/// The energy of `a − b` against `b`'s, in dB.
pub fn difference_db(a: &[f32], b: &[f32]) -> f32 {
    let (mut signal, mut error) = (0.0f64, 0.0f64);
    for (a, b) in a.iter().zip(b) {
        signal += f64::from(*b).powi(2);
        error += f64::from(a - b).powi(2);
    }
    if a.len() != b.len() || !error.is_finite() {
        return f32::INFINITY;
    }
    (10.0 * (error.max(1e-30) / signal.max(1e-30)).log10()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_are_for_one_card_and_driver() {
        let folder = std::env::temp_dir().join(format!("onset-cards-{}", std::process::id()));
        let verdicts = Verdicts::at(&folder.join("cards.toml"));
        let card = |name: &str, driver: &str| Card {
            name: name.into(),
            driver: driver.into(),
            integrated: false,
        };
        let a = card("A \"1\"", "1.0");
        assert_eq!(verdicts.get(&a), None);
        assert!(verdicts.set(&a, Verdict::Trying, ""));
        assert!(verdicts.set(&card("B", "1.0"), Verdict::Bad, "slower"));
        assert_eq!(verdicts.get(&a), Some(Verdict::Trying));
        assert!(verdicts.set(&a, Verdict::Good, "3x"));
        assert_eq!(verdicts.get(&a), Some(Verdict::Good));
        assert_eq!(verdicts.get(&card("B", "1.0")), Some(Verdict::Bad));
        // A new driver has to prove itself.
        assert_eq!(verdicts.get(&card("A \"1\"", "1.1")), None);
        std::fs::write(folder.join("cards.toml"), "nonsense [").unwrap();
        assert_eq!(verdicts.get(&a), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn differences() {
        assert!(difference_db(&[1.0, 0.0], &[1.0, 0.0]) < -100.0);
        assert!((difference_db(&[1.1, 1.0], &[1.0, 1.0]) + 23.0).abs() < 0.1);
        assert_eq!(difference_db(&[f32::NAN], &[1.0]), f32::INFINITY);
        assert_eq!(difference_db(&[1.0], &[1.0, 2.0]), f32::INFINITY);
    }
}
