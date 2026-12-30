// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Apple's window for connecting Bluetooth MIDI controllers, the one Audio MIDI Setup
//! opens too.

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};

#[link(name = "CoreAudioKit", kind = "framework")]
unsafe extern "C" {}

thread_local! {
    /// The window's controller, kept so that the window can be opened again and isn't
    /// freed while it is open.
    static WINDOW: OnceCell<Option<Retained<AnyObject>>> = const { OnceCell::new() };
}

/// Show the list of Bluetooth MIDI controllers nearby, to connect one. A connected one is
/// a MIDI port like any other. Returns whether the window could be shown; only the main
/// thread can.
pub fn show_bluetooth_midi() -> bool {
    if MainThreadMarker::new().is_none() {
        return false;
    }
    WINDOW.with(|window| {
        let Some(controller) = window.get_or_init(create) else {
            return false;
        };
        // SAFETY: `showWindow:` takes any object or nil as its sender, and this is the
        // main thread.
        unsafe {
            let _: () = msg_send![&**controller, showWindow: std::ptr::null::<AnyObject>()];
        }
        true
    })
}

fn create() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"CABTLEMIDIWindowController")?;
    // SAFETY: `new` is the documented way to make one, on the main thread, and gives an
    // object we own or nil.
    unsafe { msg_send![class, new] }
}
