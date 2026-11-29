// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The product's name and mark. The mark is an onset: a quiet lead-in, a sharp
//! transient, and its decay, drawn as rounded bars. The top bar draws it with the
//! theme's colours; the window icon is rasterised from the same bars.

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

/// Bar heights of the mark, as fractions of its height. The tallest is the transient.
pub const LOGO_BARS: [f32; 6] = [0.22, 0.32, 1.0, 0.68, 0.46, 0.3];
/// Index of the transient bar, drawn in the accent colour.
pub const LOGO_PEAK: usize = 2;
/// Bar width as a fraction of the pitch between bars.
const BAR_FILL: f32 = 0.62;

/// `(x, width, height)` of each bar for a mark `width` by `height`, bottom aligned,
/// with x measured from the mark's left edge.
pub fn logo_bars(width: f32, height: f32) -> impl Iterator<Item = (f32, f32, f32)> {
    let pitch = width / LOGO_BARS.len() as f32;
    let bar = pitch * BAR_FILL;
    LOGO_BARS.iter().enumerate().map(move |(i, h)| {
        (
            i as f32 * pitch + (pitch - bar) / 2.0,
            bar,
            (h * height).max(bar),
        )
    })
}

/// The window icon: the mark in orange and white on a dark rounded square, as RGBA.
pub fn window_icon(size: u32) -> Vec<u8> {
    const BACKGROUND: [f32; 3] = [0.09, 0.09, 0.11];
    const BARS: [f32; 3] = [0.92, 0.92, 0.94];
    const PEAK: [f32; 3] = [1.0, 0.55, 0.12];
    let s = size as f32;
    let corner = s * 0.22;
    let (mark_w, mark_h) = (s * 0.68, s * 0.6);
    let (left, bottom) = ((s - mark_w) / 2.0, (s + mark_h) / 2.0);
    let bars: Vec<_> = logo_bars(mark_w, mark_h).collect();
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            let back = coverage(rounded_rect_distance(x, y, 0.0, 0.0, s, s, corner));
            let mut color = BACKGROUND;
            for (i, &(bx, bw, bh)) in bars.iter().enumerate() {
                let d = rounded_rect_distance(x, y, left + bx, bottom - bh, bw, bh, bw / 2.0);
                let a = coverage(d);
                let fill = if i == LOGO_PEAK {
                    PEAK
                } else {
                    BARS
                };
                for c in 0..3 {
                    color[c] += (fill[c] - color[c]) * a;
                }
            }
            for c in color {
                rgba.push((c * 255.0).round() as u8);
            }
            rgba.push((back * 255.0).round() as u8);
        }
    }
    rgba
}

/// Signed distance from (x, y) to a rounded rectangle (negative inside).
fn rounded_rect_distance(x: f32, y: f32, rx: f32, ry: f32, w: f32, h: f32, r: f32) -> f32 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let (cx, cy) = (rx + w / 2.0, ry + h / 2.0);
    let qx = (x - cx).abs() - (w / 2.0 - r);
    let qy = (y - cy).abs() - (h / 2.0 - r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    outside + qx.max(qy).min(0.0) - r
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
        let icon = window_icon(size);
        assert_eq!(icon.len(), (size * size * 4) as usize);
        let alpha = |x: u32, y: u32| icon[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(size / 2, size / 2), 255);
    }

    #[test]
    fn the_peak_is_the_tallest_bar() {
        let bars: Vec<_> = logo_bars(60.0, 40.0).collect();
        let tallest = (0..bars.len())
            .max_by(|&a, &b| bars[a].2.total_cmp(&bars[b].2))
            .unwrap();
        assert_eq!(tallest, LOGO_PEAK);
    }
}
