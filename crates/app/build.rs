// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! On Windows, puts the icon and version information into the program.

fn main() {
    const ICON: &str = "../../packaging/windows/onset-dj.ico";
    println!("cargo::rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "Onset DJ")
        .set("FileDescription", "Onset DJ")
        .set(
            "LegalCopyright",
            "Copyright © 2026 Will McDonald. GPL-3.0-or-later, see NOTICE.",
        );
    // Without a resource compiler the program works, but has no icon.
    if let Err(err) = resource.compile() {
        println!("cargo::warning=no icon or version information: {err}");
    }
}
