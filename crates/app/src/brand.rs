// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The product's name and mark. The mark is a platter lit by a cyan-violet-pink stage
//! light, with grooves and the jog wheel's position marker: the same drawing as
//! `packaging/onset-dj.svg`. The top bar and the window icon both use [`mark`].

/// The product name, as shown to people.
pub const NAME: &str = "Onset DJ";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COPYRIGHT: &str = "Copyright © 2026 Will McDonald";
/// The legal notices the app shows. The additional terms in NOTICE require versions of
/// the app, and works based on it, to keep showing them.
pub const LEGAL: [&str; 6] = [
    "Onset DJ was created by Will McDonald.",
    "https://github.com/willmcdonald06/Onset-DJ",
    "This program comes with ABSOLUTELY NO WARRANTY. It is free software: you may",
    "share and change it under the GNU General Public License, version 3 or later,",
    "with the attribution terms in its NOTICE file.",
    "Run dj --license to read the licence and the third-party notices.",
];
/// The window's application id (Wayland app_id, X11 WM_CLASS).
pub const APP_ID: &str = "onset-dj";

/// The mark's drawing is this many units across.
const UNITS: f32 = 32.0;
const CENTRE: f32 = 16.0;
/// The stage light's colours, evenly spaced from [`LIGHT_FROM`] to [`LIGHT_TO`].
const LIGHT: [[f32; 3]; 3] = [
    [0x2a as f32, 0xd4 as f32, 0xf5 as f32],
    [0x8a as f32, 0x63 as f32, 0xff as f32],
    [0xff as f32, 0x4d as f32, 0x94 as f32],
];
const LIGHT_FROM: (f32, f32) = (4.0, 3.0);
const LIGHT_TO: (f32, f32) = (28.0, 29.0);
const INK: [f32; 3] = [6.0, 6.0, 9.0];
const WHITE: [f32; 3] = [255.0; 3];

/// The mark, `size` pixels square, as RGBA with a clear background.
pub fn mark(size: u32) -> Vec<u8> {
    let pixels_per_unit = size as f32 / UNITS;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let x = (px as f32 + 0.5) / pixels_per_unit;
            let y = (py as f32 + 0.5) / pixels_per_unit;
            let cover = |distance: f32| coverage(distance * pixels_per_unit);
            let from_centre = (x - CENTRE).hypot(y - CENTRE);
            let groove = |radius: f32| cover((from_centre - radius).abs() - 0.5) * 0.28;
            let marker = segment_distance((x, y), (19.1, 10.6), (23.6, 2.9)) - 1.3;
            // Painted from the bottom up.
            let layers = [
                (light(x, y), cover(from_centre - 15.0)),
                (INK, groove(11.4)),
                (INK, groove(8.4)),
                (INK, cover(from_centre - 5.2)),
                (WHITE, cover(marker)),
                (WHITE, cover(from_centre - 1.5)),
            ];
            let (mut color, mut alpha) = ([0.0; 3], 0.0);
            for (over, a) in layers {
                let out = a + alpha * (1.0 - a);
                if out > 0.0 {
                    for c in 0..3 {
                        color[c] = (over[c] * a + color[c] * alpha * (1.0 - a)) / out;
                    }
                }
                alpha = out;
            }
            rgba.extend(color.map(|c| c.round() as u8));
            rgba.push((alpha * 255.0).round() as u8);
        }
    }
    rgba
}

/// The stage light's colour at a point.
fn light(x: f32, y: f32) -> [f32; 3] {
    let (dx, dy) = (LIGHT_TO.0 - LIGHT_FROM.0, LIGHT_TO.1 - LIGHT_FROM.1);
    let along = (x - LIGHT_FROM.0) * dx + (y - LIGHT_FROM.1) * dy;
    let t = (along / (dx * dx + dy * dy)).clamp(0.0, 1.0) * 2.0;
    let i = (t as usize).min(1);
    let t = t - i as f32;
    std::array::from_fn(|c| LIGHT[i][c] + (LIGHT[i + 1][c] - LIGHT[i][c]) * t)
}

/// Distance from `p` to the line from `a` to `b`.
fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let along = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy);
    let t = along.clamp(0.0, 1.0);
    (p.0 - a.0 - dx * t).hypot(p.1 - a.1 - dy * t)
}

/// Antialiased coverage of a pixel at signed distance `d`.
fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_opaque_inside_and_clear_in_the_corner() {
        let size = 64;
        let icon = mark(size);
        assert_eq!(icon.len(), (size * size * 4) as usize);
        let alpha = |x: u32, y: u32| icon[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(size / 2, size / 2), 255);
        let spindle = ((size / 2 * size + size / 2) * 4) as usize;
        assert_eq!(icon[spindle..spindle + 3], [255, 255, 255]);
    }
}
