// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

// Draws one image (cover art) into a rectangle with rounded corners.

struct View {
    // x, y, width, height in physical pixels.
    rect: vec4<f32>,
    viewport: vec2<f32>,
    radius: f32,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0),
    );
    let c = corners[index];
    let px = view.rect.xy + c * view.rect.zw;
    let clip = vec2(px.x / view.viewport.x * 2.0 - 1.0, 1.0 - px.y / view.viewport.y * 2.0);
    var out: VsOut;
    out.pos = vec4(clip, 0.0, 1.0);
    out.uv = c;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let color = textureSample(image, image_sampler, in.uv);
    // Rounded corners: signed distance to the rounded rectangle, a pixel of softening.
    let half = view.rect.zw * 0.5;
    let p = in.pos.xy - (view.rect.xy + half);
    let r = min(view.radius, min(half.x, half.y));
    let q = abs(p) - (half - vec2(r));
    let d = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let alpha = clamp(0.5 - d, 0.0, 1.0);
    return vec4(color.rgb, color.a * alpha * view.opacity);
}
