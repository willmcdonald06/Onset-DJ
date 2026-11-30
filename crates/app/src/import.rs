// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bringing other programs' cues, loops, grids and crates into the library.
//!
//! What is already set in Onset is kept: a track with hot cues here keeps exactly those,
//! and a grid is only taken for a track whose own analysis found none. So importing
//! again adds only what's new.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use dj_engine::HOT_CUES;
use dj_import::{ImportedTrack, serato};
use dj_library::{CollectionKind, CueKind, CueLabel, Library, LibraryError, StoredCue, Track};

/// What an import did, for telling the user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// Tracks given cues, and how many cues and loops in all.
    pub tracks: usize,
    pub cues: usize,
    /// Cues with no slot left.
    pub unplaced: usize,
    /// Tracks left alone as they have cues here already.
    pub kept: usize,
    pub grids: usize,
    /// Grids with several tempos.
    pub flexible_grids: usize,
    pub crates: usize,
    /// Tracks listed in crates that aren't in the library.
    pub missing: usize,
    /// Files that couldn't be read.
    pub unreadable: usize,
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Serato: {} cues and loops on {} tracks, {} crates.",
            self.cues, self.tracks, self.crates
        )?;
        let extras = [
            (self.grids, "grids added"),
            (self.kept, "tracks kept their cues"),
            (self.unplaced, "cues didn't fit"),
            (self.flexible_grids, "flexible grids skipped"),
            (self.missing, "crate tracks not found"),
            (self.unreadable, "files unreadable"),
        ];
        let extras: Vec<String> = extras
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| format!("{n} {what}"))
            .collect();
        match extras.is_empty() {
            true => Ok(()),
            false => write!(f, " {}.", extras.join(", ")),
        }
    }
}

/// Import from Serato's tags in the library's files, and the crates in `folders`.
/// `progress` is told how many of how many tracks are done, and stops the import by
/// returning false.
pub fn serato(
    library: &mut Library,
    folders: &[PathBuf],
    now: i64,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Summary, LibraryError> {
    let mut summary = Summary::default();
    let tracks = library.tracks()?;
    for (i, track) in tracks.iter().enumerate() {
        if !progress(i, tracks.len()) {
            return Ok(summary);
        }
        match serato::read(&track.path) {
            Ok(Some(imported)) => apply(library, track, &imported, &mut summary)?,
            Ok(None) => {}
            Err(err) => {
                tracing::warn!("importing {}: {err}", track.path.display());
                summary.unreadable += 1;
            }
        }
    }
    let finder = Finder::new(&tracks);
    for folder in folders {
        for found in serato::read_crates(folder) {
            let ids: Vec<i64> = found
                .tracks
                .iter()
                .filter_map(|path| {
                    let id = finder.find(folder, path);
                    if id.is_none() {
                        summary.missing += 1;
                    }
                    id
                })
                .collect();
            if ids.is_empty() {
                continue;
            }
            let existing = library
                .collections()?
                .into_iter()
                .find(|c| c.kind == CollectionKind::Crate && c.name == found.name);
            let id = match existing {
                Some(existing) => existing.id,
                None => library.create_collection(&found.name, CollectionKind::Crate, now)?,
            };
            for track in ids {
                library.add_to_collection(id, track)?;
            }
            summary.crates += 1;
        }
    }
    Ok(summary)
}

fn apply(
    library: &mut Library,
    track: &Track,
    imported: &ImportedTrack,
    summary: &mut Summary,
) -> Result<(), LibraryError> {
    if !imported.cues.is_empty() {
        if library.hot_cues(&track.path)?.is_empty() {
            let (placed, unplaced) = dj_import::assign_slots(&imported.cues, HOT_CUES);
            let cues: Vec<StoredCue> = placed
                .into_iter()
                .map(|(slot, cue)| StoredCue {
                    slot: slot as u8,
                    kind: match cue.end {
                        Some(end) => CueKind::Loop {
                            start: cue.start,
                            end,
                        },
                        None => CueKind::Point { seconds: cue.start },
                    },
                    label: CueLabel {
                        name: cue.name.chars().take(40).collect(),
                        color: cue.color,
                    },
                })
                .collect();
            library.save_hot_cues(&track.path, &cues)?;
            summary.tracks += 1;
            summary.cues += cues.len();
            summary.unplaced += unplaced;
        } else {
            summary.kept += 1;
        }
    }
    if imported.flexible_grid {
        summary.flexible_grids += 1;
    }
    // Onset's own grids all sit on the attacks the same way, which sync relies on, so
    // another program's is only for tracks where the analysis found none.
    let unsure = track.analysis_version.is_some() && track.analysis.bpm.is_none();
    if let (true, Some(grid)) = (unsure, imported.grid) {
        library.set_user_grid(&track.path, Some((grid.bpm, grid.anchor)))?;
        summary.grids += 1;
    }
    Ok(())
}

/// Finds the library's track for a path from another program.
struct Finder<'a> {
    by_path: HashMap<&'a Path, i64>,
    /// By file name; `None` where several tracks share it.
    by_name: HashMap<&'a std::ffi::OsStr, Option<i64>>,
}

impl<'a> Finder<'a> {
    fn new(tracks: &'a [Track]) -> Self {
        let mut by_name = HashMap::new();
        for track in tracks {
            if let Some(name) = track.path.file_name() {
                by_name
                    .entry(name)
                    .and_modify(|id| *id = None)
                    .or_insert(Some(track.id));
            }
        }
        Self {
            by_path: tracks.iter().map(|t| (t.path.as_path(), t.id)).collect(),
            by_name,
        }
    }

    /// The track at `path`, which is relative to the top of some drive: `folder` or a
    /// folder above it. Failing that, the only track with that file name (the library
    /// was moved, or comes from another computer).
    fn find(&self, folder: &Path, path: &Path) -> Option<i64> {
        folder
            .ancestors()
            .find_map(|top| self.by_path.get(top.join(path).as_path()).copied())
            .or_else(|| self.by_name.get(path.file_name()?).copied().flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dj_import::{ImportedCue, ImportedGrid};
    use dj_library::{AnalysisSource, TrackAnalysis, TrackTags};

    fn track(library: &mut Library, path: &str) -> Track {
        let path = Path::new(path);
        library
            .upsert_scanned(path, 1, 1, &TrackTags::default(), 0)
            .unwrap();
        library.track(path).unwrap().unwrap()
    }

    fn imported() -> ImportedTrack {
        ImportedTrack {
            cues: vec![ImportedCue {
                slot: 1,
                start: 4.0,
                end: None,
                name: "Drop".into(),
                color: Some(0xCC0000),
            }],
            grid: Some(ImportedGrid {
                bpm: 124.0,
                anchor: 0.5,
            }),
            flexible_grid: false,
        }
    }

    #[test]
    fn cues_come_in_once_and_never_replace_what_is_set() {
        let mut library = Library::open_in_memory().unwrap();
        let a = track(&mut library, "/m/a.mp3");
        let mut summary = Summary::default();
        apply(&mut library, &a, &imported(), &mut summary).unwrap();
        let cues = library.hot_cues(&a.path).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!((cues[0].slot, cues[0].label.name.as_str()), (1, "Drop"));
        assert_eq!((summary.tracks, summary.cues, summary.kept), (1, 1, 0));

        let mut moved = imported();
        moved.cues[0].start = 9.0;
        apply(&mut library, &a, &moved, &mut summary).unwrap();
        assert_eq!(library.hot_cues(&a.path).unwrap(), cues);
        assert_eq!((summary.tracks, summary.kept), (1, 1));
    }

    #[test]
    fn grids_only_fill_in_for_a_failed_analysis() {
        let mut library = Library::open_in_memory().unwrap();
        let mut summary = Summary::default();
        // Not analysed yet: its own analysis comes first.
        let a = track(&mut library, "/m/a.mp3");
        apply(&mut library, &a, &imported(), &mut summary).unwrap();
        assert_eq!(library.user_grid(&a.path).unwrap(), None);
        for (bpm, expected) in [(Some(128.0), None), (None, Some((124.0, 0.5)))] {
            let analysis = TrackAnalysis {
                bpm,
                grid_anchor: bpm.map(|_| 0.1),
                key: None,
            };
            library
                .set_analysis(&a.path, &analysis, AnalysisSource::App, 1, None)
                .unwrap();
            let a = library.track(&a.path).unwrap().unwrap();
            apply(&mut library, &a, &imported(), &mut summary).unwrap();
            assert_eq!(library.user_grid(&a.path).unwrap(), expected);
        }
        assert_eq!(summary.grids, 1);
    }

    #[test]
    fn crate_tracks_are_found_by_path_then_by_a_name_only_one_has() {
        let mut library = Library::open_in_memory().unwrap();
        for path in ["/home/a/Music/x.mp3", "/home/a/Music/y.mp3", "/other/y.mp3"] {
            track(&mut library, path);
        }
        let tracks = library.tracks().unwrap();
        let finder = Finder::new(&tracks);
        let folder = Path::new("/home/a/Music");
        let find = |path: &str| {
            let id = finder.find(folder, Path::new(path))?;
            tracks.iter().find(|t| t.id == id).map(|t| t.path.clone())
        };
        let music = |name: &str| Some(folder.join(name));
        assert_eq!(find("home/a/Music/y.mp3"), music("y.mp3"));
        assert_eq!(find("Users/b/Music/x.mp3"), music("x.mp3"));
        assert_eq!(find("Users/b/Music/y.mp3"), None, "two have that name");
        assert_eq!(find("Users/b/Music/z.mp3"), None);
    }

    #[test]
    fn the_summary_mentions_only_what_happened() {
        let summary = Summary {
            tracks: 2,
            cues: 5,
            kept: 1,
            ..Summary::default()
        };
        assert_eq!(
            summary.to_string(),
            "Serato: 5 cues and loops on 2 tracks, 0 crates. 1 tracks kept their cues."
        );
    }
}
