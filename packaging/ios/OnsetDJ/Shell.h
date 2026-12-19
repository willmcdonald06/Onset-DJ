// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

#import <UIKit/UIKit.h>

/// In Rust (crates/ios). Run the app; only returns if it couldn't start.
void onset_dj_main(void);
/// In Rust. How much of the window's bottom the keyboard covers, in points.
void onset_keyboard(float height);
/// In Rust. The folders the user picked that are there now.
void onset_folders(const char *const *paths, size_t count);

/// Follow the keyboard, and find the folders picked earlier.
void startShell(void);
