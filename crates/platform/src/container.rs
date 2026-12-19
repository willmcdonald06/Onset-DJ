// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saved paths, on iOS. An app's own folder is named by a number that changes when the
//! app is updated or restored, so a path saved before may point to a folder that is gone.

use std::path::{Path, PathBuf};

/// Above an app's own folder, whatever is above this (it differs in the simulator).
const CONTAINERS: &str = "Containers/Data/Application";

/// A path saved by an earlier run, as it is now. Only changes paths in the app's own
/// folder on iOS.
pub fn relocate(path: PathBuf) -> PathBuf {
    if !cfg!(target_os = "ios") {
        return path;
    }
    let Some(home) = crate::home() else {
        return path;
    };
    // Paths are saved with links resolved, and /var is one.
    moved(&path, &crate::canonical(home)).unwrap_or(path)
}

/// `path` under `home`, if it was in an app's folder somewhere else.
fn moved(path: &Path, home: &Path) -> Option<PathBuf> {
    let own = home.ancestors().find(|a| a.ends_with(CONTAINERS))?;
    let theirs = path.ancestors().find(|a| a.ends_with(CONTAINERS))?;
    // Another app's folder, shared with this one, has its own place.
    if crate::canonical(theirs) != crate::canonical(own) && theirs.exists() {
        return None;
    }
    let mut inside = path.strip_prefix(theirs).ok()?.components();
    inside.next()?;
    let target = home.join(inside.as_path());
    (target != path).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_own_folder_is_found_again() {
        let home = Path::new("/private/var/mobile/Containers/Data/Application/NEW");
        let old = "/private/var/mobile/Containers/Data/Application/OLD";
        let is = |path: &str| moved(Path::new(path), home);
        assert_eq!(
            is(&format!("{old}/Documents/a/b.mp3")),
            Some(home.join("Documents/a/b.mp3"))
        );
        // The folder itself.
        assert_eq!(
            is(&format!("{old}/Documents")),
            Some(home.join("Documents"))
        );
        // Already right, or not in there.
        assert_eq!(is(&home.join("Documents/a.mp3").to_string_lossy()), None);
        assert_eq!(is("/private/var/mobile/Library/LiveFiles/USB/a.mp3"), None);
        assert_eq!(is("/private/var/mobile/Containers/Data/Application"), None);
    }

    #[test]
    fn elsewhere_paths_stay() {
        let path = PathBuf::from("/x/Containers/Data/Application/OLD/a.mp3");
        assert_eq!(relocate(path.clone()), path);
    }
}
