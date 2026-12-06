// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window's edges that something else has: a rounded corner or camera, the system's
//! bars, the on-screen keyboard. The delegate lays out what is left; here that is moved
//! into place, with what reaches its sides carried on to the window's.

use winit::window::Window;

use crate::scene::{Rect, Scene};

/// Physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Insets {
    /// Those of `window`. None but on iOS.
    pub fn of(window: &Window) -> Self {
        if cfg!(not(target_os = "ios")) {
            return Self::default();
        }
        // There the inner size is the safe area's, and the outer one the window's.
        let (Ok(inner), Ok(outer)) = (window.inner_position(), window.outer_position()) else {
            return Self::default();
        };
        let (safe, whole) = (window.inner_size(), window.outer_size());
        let left = (inner.x - outer.x).max(0) as f32;
        let top = (inner.y - outer.y).max(0) as f32;
        let keyboard = dj_platform::keyboard_height() * window.scale_factor() as f32;
        Self {
            left,
            top,
            right: (whole.width as f32 - left - safe.width as f32).max(0.0),
            bottom: (whole.height as f32 - top - safe.height as f32).max(keyboard),
        }
    }

    /// What is left of a window this size.
    pub fn shrink(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let left = |size: u32, a: f32, b: f32| (size as f32 - a - b).max(1.0) as u32;
        (
            left(width, self.left, self.right),
            left(height, self.top, self.bottom),
        )
    }

    /// Where a point of the window is in what is left.
    pub fn inside(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x - self.left, y - self.top)
    }

    /// Move a scene drawn for what is left, `width` wide, into the window.
    pub fn place(&self, scene: &mut Scene, width: f32) {
        if *self == Self::default() {
            return;
        }
        // Waveforms are always as wide as the window.
        for w in &mut scene.waveforms {
            if !w.vertical && spans(w.x, w.width, width) {
                w.x -= self.left;
                w.width += self.left + self.right;
                w.start_frame -= f64::from(self.left) * w.frames_per_pixel;
            }
            w.x += self.left;
            w.y += self.top;
        }
        let rects = scene
            .rects
            .iter_mut()
            .chain(&mut scene.overlay)
            .chain(&mut scene.popup_rects);
        for rect in rects {
            self.place_rect(rect, width);
        }
        for text in scene.texts.iter_mut().chain(&mut scene.popup_texts) {
            text.x += self.left;
            text.y += self.top;
        }
    }

    fn place_rect(&self, rect: &mut Rect, width: f32) {
        if spans(rect.x, rect.width, width) {
            rect.x -= self.left;
            rect.width += self.left + self.right;
        }
        rect.x += self.left;
        rect.y += self.top;
    }
}

/// From one side to the other, give or take rounding.
fn spans(x: f32, width: f32, whole: f32) -> bool {
    x <= 0.5 && x + width >= whole - 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Color, Text};

    const INSETS: Insets = Insets {
        left: 50.0,
        top: 10.0,
        right: 40.0,
        bottom: 20.0,
    };

    #[test]
    fn what_is_left_is_smaller_and_points_follow() {
        assert_eq!(INSETS.shrink((1000, 600)), (910, 570));
        assert_eq!(INSETS.inside((50.0, 10.0)), (0.0, 0.0));
        assert_eq!(Insets::default().shrink((1000, 600)), (1000, 600));
    }

    #[test]
    fn full_width_stays_full_width() {
        let mut scene = Scene::default();
        let rect = |x, width| Rect::new(x, 100.0, width, 30.0, Color::WHITE);
        scene.rects = vec![rect(0.0, 910.0), rect(6.0, 400.0)];
        scene.texts = vec![Text::new("a", 8.0, 9.0, 12.0, Color::WHITE)];
        INSETS.place(&mut scene, 910.0);
        let placed: Vec<_> = scene.rects.iter().map(|r| (r.x, r.y, r.width)).collect();
        assert_eq!(placed, [(0.0, 110.0, 1000.0), (56.0, 110.0, 400.0)]);
        assert_eq!((scene.texts[0].x, scene.texts[0].y), (58.0, 19.0));
    }
}
