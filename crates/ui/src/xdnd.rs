// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where files being dragged over the window are, on X11 and XWayland.
//!
//! winit 0.30 says which files, but drops the position that comes with them. (The
//! pointer's own position is no use: XWayland doesn't update it during a drag from a
//! Wayland program.) So this reads the drag messages as Xlib takes them off the wire for
//! winit. winit 0.31 reports the position itself; this can go then.

use std::ffi::{c_int, c_ulong};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use winit::raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
use winit::window::Window;
use x11_dl::xlib::{ClientMessage, Display, XEvent, Xlib, xEvent};

type WireToEvent = unsafe extern "C" fn(*mut Display, *mut XEvent, *mut xEvent) -> c_int;

/// What Xlib used before, set once the hook is in.
static ORIGINAL: OnceLock<WireToEvent> = OnceLock::new();
/// The atom of the message that carries the position.
static POSITION: AtomicUsize = AtomicUsize::new(0);
/// The last position, as XDND packs it: root window coordinates, `x << 16 | y`.
static LAST: AtomicIsize = AtomicIsize::new(-1);

/// Start noting drag positions, if `window` is an X11 one.
pub fn install(window: &Window) {
    let Ok(handle) = window.display_handle() else {
        return;
    };
    let RawDisplayHandle::Xlib(handle) = handle.as_raw() else {
        return;
    };
    let Some(display) = handle.display else {
        return;
    };
    if ORIGINAL.get().is_some() {
        return;
    }
    let xlib = match Xlib::open() {
        Ok(xlib) => xlib,
        Err(err) => {
            tracing::warn!("drop positions not available: {err}");
            return;
        }
    };
    let display = display.as_ptr().cast::<Display>();
    // SAFETY: winit keeps the display open for as long as the app runs, and made Xlib
    // safe to call from several threads. The converter being put back is the one just
    // taken out, and the library isn't unloaded: winit has it open too.
    unsafe {
        let atom = (xlib.XInternAtom)(display, c"XdndPosition".as_ptr(), 0);
        POSITION.store(atom as usize, Ordering::Relaxed);
        // Read what is there by taking it out, so that the hook never runs without it.
        let Some(original) = (xlib.XESetWireToEvent)(display, ClientMessage, None) else {
            return;
        };
        let _ = ORIGINAL.set(original);
        (xlib.XESetWireToEvent)(display, ClientMessage, Some(hook));
    }
}

unsafe extern "C" fn hook(display: *mut Display, event: *mut XEvent, wire: *mut xEvent) -> c_int {
    let Some(original) = ORIGINAL.get() else {
        return 0;
    };
    // SAFETY: Xlib's own arguments, for its own converter, which fills in `event`: a
    // client message, as this is only called for those.
    unsafe {
        let result = original(display, event, wire);
        let message = (*event).client_message;
        if message.message_type == POSITION.load(Ordering::Relaxed) as c_ulong {
            LAST.store(message.data.get_long(2) as isize, Ordering::Relaxed);
        }
        result
    }
}

/// Where the files being dragged are, in `window`'s physical pixels.
pub fn position(window: &Window) -> Option<(f32, f32)> {
    let packed = LAST.load(Ordering::Relaxed);
    if packed < 0 {
        return None;
    }
    let (x, y) = unpack(packed);
    let origin = window.inner_position().ok()?;
    Some(((x - origin.x) as f32, (y - origin.y) as f32))
}

fn unpack(packed: isize) -> (i32, i32) {
    (((packed >> 16) & 0xffff) as i32, (packed & 0xffff) as i32)
}

#[cfg(test)]
mod tests {
    #[test]
    fn positions_unpack() {
        assert_eq!(super::unpack((1920 << 16) | 1079), (1920, 1079));
        assert_eq!(super::unpack(0), (0, 0));
    }
}
