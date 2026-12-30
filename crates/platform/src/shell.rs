// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the app and the program that started it tell each other, on systems where that
//! program is more than a way in (iOS: the Xcode project).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// What only the shell can do. Called on the main thread.
#[derive(Debug, Clone, Copy)]
pub struct Shell {
    /// Let the user pick a folder to play from. It turns up in the picked folders.
    pub pick_folder: fn(),
    /// Stop using the folder picked last. Returns whether there was one.
    pub forget_folder: fn() -> bool,
    /// Show a folder in the system's file manager. Returns whether it can.
    pub show_folder: fn(&Path) -> bool,
    /// Show the system's list of Bluetooth MIDI controllers nearby, to connect one. A
    /// connected one is a MIDI port like any other.
    pub connect_bluetooth: fn(),
}

static SHELL: OnceLock<Shell> = OnceLock::new();
static PICKED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static GPU_WORK: Mutex<()> = Mutex::new(());
static BACKGROUND: AtomicBool = AtomicBool::new(false);
static KEYBOARD: AtomicU32 = AtomicU32::new(0);

/// Later calls change nothing.
pub fn set_shell(shell: Shell) {
    let _ = SHELL.set(shell);
}

pub fn shell() -> Option<Shell> {
    SHELL.get().copied()
}

fn picked() -> MutexGuard<'static, Vec<PathBuf>> {
    PICKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folders the user lets the app use, outside its own.
pub fn set_picked_folders(folders: Vec<PathBuf>) {
    *picked() = folders;
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn picked_folders() -> Vec<PathBuf> {
    picked().clone()
}

/// The app is leaving the front, or back there. Behind, iOS ends apps that use the
/// graphics card.
pub fn set_background(background: bool) {
    BACKGROUND.store(background, Ordering::SeqCst);
}

/// Work on the graphics card that isn't drawing: keep what this gives for as long as it
/// takes. `None` if the app isn't in front; the work has to wait.
pub fn gpu_work() -> Option<MutexGuard<'static, ()>> {
    let guard = GPU_WORK.lock().unwrap_or_else(PoisonError::into_inner);
    match BACKGROUND.load(Ordering::SeqCst) {
        true => None,
        false => Some(guard),
    }
}

/// Wait for such work to end, for `timeout` at the most. Returns whether it did.
pub fn wait_for_gpu_work(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while let Err(TryLockError::WouldBlock) = GPU_WORK.try_lock() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// How much of the window's bottom the on-screen keyboard covers, in logical pixels.
pub fn set_keyboard_height(height: f32) {
    KEYBOARD.store(height.max(0.0).to_bits(), Ordering::Relaxed);
}

pub fn keyboard_height() -> f32 {
    f32::from_bits(KEYBOARD.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_on_the_gpu_waits_for_the_front() {
        let work = gpu_work();
        assert!(work.is_some());
        set_background(true);
        assert!(!wait_for_gpu_work(Duration::from_millis(20)));
        drop(work);
        assert!(wait_for_gpu_work(Duration::ZERO));
        assert!(gpu_work().is_none());
        set_background(false);
        assert!(gpu_work().is_some());
    }
}
