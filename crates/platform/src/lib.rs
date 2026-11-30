// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What differs between operating systems, in one place: where files live, removable
//! drives, thread priority, local time and the console.
//!
//! Not RT-safe.

use std::path::{Path, PathBuf};

/// The user's home folder.
pub fn home() -> Option<PathBuf> {
    let name = match cfg!(windows) {
        true => "USERPROFILE",
        false => "HOME",
    };
    absolute(name)
}

/// An environment variable holding an absolute path. The XDG spec says an empty or
/// relative path counts as not set.
fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The app's settings folder: `~/.config/dj` (Linux),
/// `~/Library/Application Support/dj` (macOS) or `%APPDATA%\dj` (Windows).
pub fn config_dir() -> PathBuf {
    app_dir("XDG_CONFIG_HOME", ".config", "APPDATA", "AppData/Roaming")
}

/// The app's data folder: `~/.local/share/dj` (Linux),
/// `~/Library/Application Support/dj` (macOS) or `%LOCALAPPDATA%\dj` (Windows).
pub fn data_dir() -> PathBuf {
    app_dir(
        "XDG_DATA_HOME",
        ".local/share",
        "LOCALAPPDATA",
        "AppData/Local",
    )
}

fn app_dir(xdg: &str, unix: &str, windows_variable: &str, windows: &str) -> PathBuf {
    let home = home().unwrap_or_default();
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        absolute(windows_variable).unwrap_or_else(|| home.join(windows))
    } else {
        absolute(xdg).unwrap_or_else(|| home.join(unix))
    };
    base.join("dj")
}

/// The user's music folder, whether or not it exists.
pub fn music_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Some(folder) = windows::music_dir() {
        return Some(folder);
    }
    home().map(|home| home.join("Music"))
}

/// `path` made absolute, with links resolved: the one form paths are stored and compared
/// in. Unlike [`std::fs::canonicalize`], on Windows it is an ordinary path (`C:\Music`)
/// rather than a `\\?\` one wherever that works.
pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    dunce::canonicalize(path)
}

/// [`canonicalize`], or `path` itself if that fails (it doesn't exist, say).
pub fn canonical(path: impl Into<PathBuf>) -> PathBuf {
    let path = path.into();
    canonicalize(&path).unwrap_or(path)
}

/// The characters that separate folders in a path.
pub const SEPARATORS: &str = match cfg!(windows) {
    true => "\\/",
    false => "/",
};

/// Mounted removable drives (USB sticks, SD cards).
pub fn removable_drives() -> Vec<PathBuf> {
    let mut drives = drives();
    drives.sort();
    drives
}

#[cfg(target_os = "linux")]
fn drives() -> Vec<PathBuf> {
    // Desktop automounters put drives under /run/media/$USER or /media/$USER; a bare
    // /media/<name> is common on single-user systems like the CM5.
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    mounts
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        // /proc/mounts escapes spaces as \040.
        .map(|point| point.replace("\\040", " "))
        .filter(|point| point.starts_with("/run/media/") || point.starts_with("/media/"))
        .map(PathBuf::from)
        .collect()
}

#[cfg(target_os = "macos")]
fn drives() -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir("/Volumes") else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        // The system disk shows up here as a link to /.
        .filter(|path| canonicalize(path).is_ok_and(|p| p != Path::new("/")))
        .collect()
}

#[cfg(windows)]
fn drives() -> Vec<PathBuf> {
    windows::removable_drives()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn drives() -> Vec<PathBuf> {
    Vec::new()
}

/// How far to lower a background thread's priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// Below the audio and UI threads: work somebody is waiting for.
    Low,
    /// Only when nothing else wants the processor.
    Lowest,
}

/// Lower this thread's priority (Linux and Windows; does nothing elsewhere). Returns
/// whether it could be.
pub fn lower_thread_priority(priority: Priority) -> bool {
    #[cfg(target_os = "linux")]
    {
        let nice = match priority {
            Priority::Low => 10,
            Priority::Lowest => 19,
        };
        // SAFETY: plain syscalls on this thread's own id; no memory is passed.
        unsafe {
            let tid = libc::gettid();
            libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, nice) == 0
        }
    }
    #[cfg(windows)]
    {
        windows::lower_thread_priority(priority)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = priority;
        true
    }
}

/// Stop (`true`) or continue a child process. Windows has no such thing: start the child
/// with [`background_command`] instead, so it gives way.
pub fn pause_child(child: &std::process::Child, stop: bool) {
    #[cfg(unix)]
    {
        let signal = match stop {
            true => libc::SIGSTOP,
            false => libc::SIGCONT,
        };
        // SAFETY: kill only takes a pid and a signal number. The child has not been
        // waited for, so its pid is still ours.
        unsafe {
            libc::kill(child.id() as libc::pid_t, signal);
        }
    }
    #[cfg(not(unix))]
    let _ = (child, stop);
}

/// A command for long background work: on Windows at idle priority and without a console
/// window popping up.
pub fn background_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(windows::BACKGROUND_PROCESS);
    }
    command
}

/// The command that runs Python 3.
pub const PYTHON: &str = match cfg!(windows) {
    true => "py",
    false => "python3",
};

/// The command that opens a folder in the file manager.
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "open"
} else if cfg!(windows) {
    "explorer"
} else {
    "xdg-open"
};

/// A moment in the user's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 is Sunday.
    pub weekday: u32,
}

/// Unix seconds as local calendar time.
pub fn local_time(unix: i64) -> Option<LocalTime> {
    #[cfg(unix)]
    {
        let time = unix as libc::time_t;
        // SAFETY: `localtime_r` only writes the `tm` we pass and reads `time`; both live
        // on this stack frame. A zeroed `tm` is a valid value of the plain C struct.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&time, &mut tm).is_null() {
                return None;
            }
            tm
        };
        Some(LocalTime {
            year: tm.tm_year + 1900,
            month: tm.tm_mon as u32 + 1,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
            weekday: tm.tm_wday as u32,
        })
    }
    #[cfg(windows)]
    {
        windows::local_time(unix)
    }
}

/// A program without a console of its own (a Windows GUI program) prints to the console
/// it was started from, if any. Does nothing elsewhere.
pub fn attach_console() {
    #[cfg(windows)]
    windows::attach_console();
}

#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, GetCurrentThread, IDLE_PRIORITY_CLASS, SetThreadPriority,
        THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_IDLE,
    };
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    use windows_sys::Win32::UI::Shell::{FOLDERID_Music, SHGetKnownFolderPath};

    use super::{LocalTime, Priority};

    pub const BACKGROUND_PROCESS: u32 = IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW;
    /// `DRIVE_REMOVABLE` of GetDriveTypeW.
    const REMOVABLE: u32 = 2;
    /// 1601 to 1970 in FILETIME units (100 ns).
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;

    pub fn music_dir() -> Option<PathBuf> {
        let mut wide = std::ptr::null_mut();
        // SAFETY: on success `wide` is a NUL-terminated string we own until the free,
        // which is required whatever the result.
        unsafe {
            let result = SHGetKnownFolderPath(&FOLDERID_Music, 0, std::ptr::null_mut(), &mut wide);
            let path = (result == 0 && !wide.is_null()).then(|| {
                let length = (0..).take_while(|&i| *wide.add(i) != 0).count();
                let text = OsString::from_wide(std::slice::from_raw_parts(wide, length));
                PathBuf::from(text)
            });
            CoTaskMemFree(wide as *const _);
            path
        }
    }

    pub fn removable_drives() -> Vec<PathBuf> {
        // SAFETY: takes nothing; GetDriveTypeW reads the NUL-terminated root given.
        let mask = unsafe { GetLogicalDrives() };
        (0..26u16)
            .filter(|i| mask & (1 << i) != 0)
            .filter(|i| {
                let root = [b'A' as u16 + i, b':' as u16, b'\\' as u16, 0];
                unsafe { GetDriveTypeW(root.as_ptr()) == REMOVABLE }
            })
            .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i as u8) as char)))
            // Card readers have a letter even when empty.
            .filter(|root| std::fs::read_dir(root).is_ok())
            .collect()
    }

    pub fn lower_thread_priority(priority: Priority) -> bool {
        let level = match priority {
            Priority::Low => THREAD_PRIORITY_BELOW_NORMAL,
            Priority::Lowest => THREAD_PRIORITY_IDLE,
        };
        // SAFETY: acts on this thread through its pseudo-handle.
        unsafe { SetThreadPriority(GetCurrentThread(), level) != 0 }
    }

    pub fn local_time(unix: i64) -> Option<LocalTime> {
        let ticks = unix.checked_mul(10_000_000)?.checked_add(UNIX_EPOCH)?;
        let ticks = u64::try_from(ticks).ok()?;
        let file_time = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        // SAFETY: both calls only read and write the structs passed, all on this stack
        // frame; a zeroed SYSTEMTIME is valid, and no zone means the current one.
        let t = unsafe {
            let mut utc: SYSTEMTIME = std::mem::zeroed();
            let mut local: SYSTEMTIME = std::mem::zeroed();
            if FileTimeToSystemTime(&file_time, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            {
                return None;
            }
            local
        };
        Some(LocalTime {
            year: t.wYear as i32,
            month: t.wMonth as u32,
            day: t.wDay as u32,
            hour: t.wHour as u32,
            minute: t.wMinute as u32,
            second: t.wSecond as u32,
            weekday: t.wDayOfWeek as u32,
        })
    }

    pub fn attach_console() {
        // SAFETY: takes no memory. Failing (no parent console) is fine.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_absolute_and_named_for_the_app() {
        for folder in [config_dir(), data_dir()] {
            assert!(folder.is_absolute(), "{}", folder.display());
            assert!(folder.ends_with("dj"));
        }
        assert!(music_dir().is_some_and(|m| m.is_absolute()));
    }

    #[test]
    fn canonical_paths_are_ordinary_and_missing_ones_are_kept() {
        let path = canonicalize(&std::env::temp_dir()).unwrap();
        assert!(!path.to_string_lossy().starts_with("\\\\?\\"), "{path:?}");
        let missing = PathBuf::from("no/such/folder");
        assert_eq!(canonical(&missing), missing);
    }

    #[test]
    fn local_time_is_within_a_day_of_utc() {
        // 2026-11-29 12:00:00 UTC, a Sunday.
        let t = local_time(1_795_953_600).unwrap();
        assert_eq!((t.year, t.month), (2026, 11));
        assert!((28..=30).contains(&t.day), "{t:?}");
        assert_eq!(t.weekday, (t.day + 6) % 7, "{t:?}");
        assert_eq!(t.second, 0);
    }

    #[test]
    fn priority_can_be_lowered() {
        std::thread::spawn(|| {
            assert!(lower_thread_priority(Priority::Low));
            assert!(lower_thread_priority(Priority::Lowest));
        })
        .join()
        .unwrap();
    }
}
