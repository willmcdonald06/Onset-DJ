// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop program. Run `dj --help` for options and keys.

// A release build on Windows is a window, with no console behind it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    dj_app::desktop::main()
}
