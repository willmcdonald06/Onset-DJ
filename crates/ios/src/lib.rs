// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app on iPhone and iPad. The Xcode project in `packaging/ios` links this and calls
//! [`onset_dj_main`]; the rest of the app knows nothing of it.

#![cfg(target_os = "ios")]

use std::ffi::{CStr, CString, OsStr, c_char};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

// In packaging/ios/OnsetDJ/Shell.m.
unsafe extern "C" {
    fn onset_pick_folder();
    fn onset_forget_folder() -> bool;
    fn onset_show_folder(path: *const c_char) -> bool;
    fn onset_connect_bluetooth();
}

/// How much of the window's bottom the keyboard covers, in points.
#[unsafe(no_mangle)]
pub extern "C" fn onset_keyboard(height: f32) {
    dj_platform::set_keyboard_height(height);
}

/// The folders the user picked that are there now.
///
/// # Safety
///
/// `paths` points to `count` NUL-terminated strings, valid during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn onset_folders(paths: *const *const c_char, count: usize) {
    let folders = (0..count)
        .map(|i| {
            // SAFETY: as promised by the caller.
            let path = unsafe { CStr::from_ptr(*paths.add(i)) };
            dj_platform::canonical(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
        })
        .collect();
    dj_platform::set_picked_folders(folders);
}

fn pick_folder() {
    // SAFETY: takes nothing. The app calls this on the main thread.
    unsafe { onset_pick_folder() }
}

fn forget_folder() -> bool {
    // SAFETY: takes nothing.
    unsafe { onset_forget_folder() }
}

fn show_folder(folder: &Path) -> bool {
    let Ok(path) = CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated string, which the call only reads.
    unsafe { onset_show_folder(path.as_ptr()) }
}

fn connect_bluetooth() {
    // SAFETY: takes nothing. The app calls this on the main thread.
    unsafe { onset_connect_bluetooth() }
}

/// Run the app. Called from the Xcode project's `main`, on the main thread. Only returns
/// if the app couldn't start.
#[unsafe(no_mangle)]
pub extern "C" fn onset_dj_main() {
    log_to_stderr();
    if let Err(err) = run() {
        tracing::error!("{err:#}");
    }
}

fn run() -> anyhow::Result<()> {
    dj_platform::set_shell(dj_platform::Shell {
        pick_folder,
        forget_folder,
        show_folder,
        connect_bluetooth,
    });
    let event_loop = dj_ui::EventLoop::new()?;
    dj_app::run_on(event_loop)
}

/// Xcode's console shows standard error.
fn log_to_stderr() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        // winit warns on every pass of its loop.
        "info,wgpu_core=error,wgpu_hal=warn,winit=error,symphonia_core=error".into()
    });
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(filter)
        .try_init();
}
