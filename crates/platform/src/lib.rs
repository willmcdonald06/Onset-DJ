// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What differs between operating systems, in one place: where files live, removable
//! drives, thread priority, local time and the console.
//!
//! Not RT-safe.

#[cfg(target_os = "macos")]
mod bluetooth;
mod container;
mod shell;

#[cfg(target_os = "macos")]
pub use bluetooth::show_bluetooth_midi;
pub use container::relocate;
pub use shell::{
    Shell, gpu_work, keyboard_height, set_background, set_keyboard_height, set_picked_folders,
    set_shell, shell, wait_for_gpu_work,
};

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Where the app keeps things, on systems where only what starts the app knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub config: PathBuf,
    pub data: PathBuf,
    /// Tracks and recordings, where the user can get at them.
    pub music: Option<PathBuf>,
}

static FOLDERS: OnceLock<Folders> = OnceLock::new();

/// Use `folders` rather than the system's usual ones. Call it before anything else here;
/// returns whether it was the first call (later ones change nothing).
pub fn set_folders(folders: Folders) -> bool {
    FOLDERS.set(folders).is_ok()
}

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
/// `~/Library/Application Support/dj` (macOS, iOS) or `%APPDATA%\dj` (Windows), unless
/// [`set_folders`] gave another.
pub fn config_dir() -> PathBuf {
    if let Some(folders) = FOLDERS.get() {
        return folders.config.clone();
    }
    app_dir("XDG_CONFIG_HOME", ".config", "APPDATA", "AppData/Roaming")
}

/// The app's data folder: `~/.local/share/dj` (Linux),
/// `~/Library/Application Support/dj` (macOS, iOS) or `%LOCALAPPDATA%\dj` (Windows),
/// unless [`set_folders`] gave another.
pub fn data_dir() -> PathBuf {
    if let Some(folders) = FOLDERS.get() {
        return folders.data.clone();
    }
    app_dir(
        "XDG_DATA_HOME",
        ".local/share",
        "LOCALAPPDATA",
        "AppData/Local",
    )
}

fn app_dir(xdg: &str, unix: &str, windows_variable: &str, windows: &str) -> PathBuf {
    let home = home().unwrap_or_default();
    let base = if cfg!(target_vendor = "apple") {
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
    if let Some(folders) = FOLDERS.get() {
        return folders.music.clone();
    }
    #[cfg(windows)]
    if let Some(folder) = windows::music_dir() {
        return Some(folder);
    }
    let name = match cfg!(target_os = "ios") {
        // What the Files app shows of the app.
        true => "Documents",
        false => "Music",
    };
    home().map(|home| home.join(name))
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

/// Mounted removable drives (USB sticks, SD cards). On iOS, the folders the user picked,
/// which is the only way to one.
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
    // Those that are there: a USB drive may be unplugged.
    let mut drives = shell::picked_folders();
    drives.retain(|path| path.is_dir());
    drives
}

/// How far to lower a background thread's priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// Below the audio and UI threads: work somebody is waiting for.
    Low,
    /// Only when nothing else wants the processor.
    Lowest,
}

/// Lower this thread's priority. Returns whether it could be.
pub fn lower_thread_priority(priority: Priority) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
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
    #[cfg(target_vendor = "apple")]
    {
        // Not QOS_CLASS_BACKGROUND for the lowest: it is kept to the slow cores, with slow
        // disk access, and stems a deck waits for would never come.
        let class = match priority {
            Priority::Low => apple::QOS_CLASS_USER_INITIATED,
            Priority::Lowest => apple::QOS_CLASS_UTILITY,
        };
        // SAFETY: acts on this thread; no memory is passed.
        unsafe { apple::pthread_set_qos_class_self_np(class, 0) == 0 }
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple",
        windows
    )))]
    {
        let _ = priority;
        true
    }
}

/// The command that opens a folder in the file manager.
const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "open"
} else if cfg!(windows) {
    "explorer"
} else {
    "xdg-open"
};

/// Open the file manager on `folder`.
pub fn show_folder(folder: &Path) -> Result<(), String> {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return match shell() {
            Some(shell) if (shell.show_folder)(folder) => Ok(()),
            _ => Err("this folder can't be shown here".to_string()),
        };
    }
    std::process::Command::new(FILE_MANAGER)
        .arg(folder)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("can't run {FILE_MANAGER}: {err}"))
}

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

/// From pthread/qos.h and sys/qos.h, which `libc` doesn't have.
#[cfg(target_vendor = "apple")]
mod apple {
    use std::ffi::{c_int, c_uint};

    pub const QOS_CLASS_USER_INITIATED: c_uint = 0x19;
    pub const QOS_CLASS_UTILITY: c_uint = 0x11;

    unsafe extern "C" {
        pub fn pthread_set_qos_class_self_np(class: c_uint, relative: c_int) -> c_int;
    }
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
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_IDLE,
    };
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    use windows_sys::Win32::UI::Shell::{FOLDERID_Music, SHGetKnownFolderPath};

    use super::{LocalTime, Priority};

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
