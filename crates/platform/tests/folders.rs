// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! On its own, as the folders are set for the whole process.

use dj_platform::{Folders, config_dir, data_dir, music_dir, set_folders};

#[test]
fn folders_given_are_used_and_only_once() {
    let root = std::env::temp_dir();
    let folders = Folders {
        config: root.join("a"),
        data: root.join("b"),
        music: None,
    };
    assert!(set_folders(folders.clone()));
    let other = Folders {
        config: root.join("c"),
        ..folders.clone()
    };
    assert!(!set_folders(other));
    assert_eq!(config_dir(), folders.config);
    assert_eq!(data_dir(), folders.data);
    assert_eq!(music_dir(), None);
}
