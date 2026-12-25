// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

// Draws one waveform view: per pixel column, the max of the 1-3 summary bins under it,
// as three layered bands around the centre line.

struct View {
    // x, y, width, height in physical pixels.
    rect: vec4<f32>,
    viewport: vec2<f32>,
    // Where the chosen level starts in the texture, and how many bins it has.
    level_offset: u32,
    level_len: u32,
    // Bin (at the chosen level) under the left edge, and the fractional part.
    first_bin: i32,
    tex_width: u32,
    bin_frac: f32,
    bins_per_px: f32,
    span: u32,
    brightness: f32,
    // 0 = spectrum colours, 1 = three bands, 2 = tone.
    style: u32,
    // 1: time runs up the view (later audio higher), amplitude across it.
    vertical: u32,
    // Tone's colour.
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var bins: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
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
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var column = in.pos.x - view.rect.x;
    if (view.vertical == 1u) {
        column = view.rect.y + view.rect.w - in.pos.y;
    }
    let position = view.bin_frac + column * view.bins_per_px;
    let base = view.first_bin + i32(floor(position));
    var v = vec4(0.0);
    for (var i = 0u; i < view.span; i++) {
        let bin = base + i32(i);
        if (bin >= 0 && bin < i32(view.level_len)) {
            let index = view.level_offset + u32(bin);
            let texel = vec2(i32(index % view.tex_width), i32(index / view.tex_width));
            v = max(v, textureLoad(bins, texel, 0));
        }
    }

    var half = view.rect.w * 0.5;
    var d = abs(in.pos.y - (view.rect.y + half)) / half;
    if (view.vertical == 1u) {
        half = view.rect.z * 0.5;
        d = abs(in.pos.x - (view.rect.x + half)) / half;
    }
    // Bands: r = low, g = mid, b = high, a = full-signal peak. A gentle curve makes
    // quieter bands readable.
    let low = pow(v.r, 0.8);
    let mid = pow(v.g, 0.8);
    let high = pow(v.b, 0.8);
    let peak = pow(v.a, 0.8);
    if (d > peak) {
        discard;
    }
    var color: vec3<f32>;
    // About a pixel, in units of the half height, to soften the edges between layers.
    let aa = 1.2 / half;
    if (view.style == 2u) {
        // Tone: one hue, the deck's. The bass is a deep body of it, the mids a lighter
        // layer over that, the highs a pale core; shaded towards the outer edge so the
        // shape reads as depth rather than a flat block.
        let t = view.tint.rgb;
        let body = t * 0.42;
        let mids = mix(t, vec3(1.0), 0.18);
        let highs = mix(t, vec3(1.0), 0.72);
        let edge = d / max(peak, 0.001);
        color = body * mix(1.0, 0.55, edge);
        color = mix(color, t * 0.78, 1.0 - smoothstep(low - aa, low + aa, d));
        color = mix(color, mids, 1.0 - smoothstep(mid - aa, mid + aa, d));
        color = mix(color, highs, 1.0 - smoothstep(high * 0.8 - aa, high * 0.8 + aa, d));
    } else if (view.style == 1u) {
        // Three bands, layered from the outside in: a deep blue body for the bass, amber
        // mids over it, a white core for the highs. Edges between layers are softened,
        // and each layer darkens towards its outer edge so the shape has depth.
        let blue = vec3(0.10, 0.32, 0.92);
        let amber = vec3(0.98, 0.58, 0.16);
        let white = vec3(0.96, 0.95, 0.92);
        let edge = d / max(peak, 0.001);
        color = vec3(0.08, 0.12, 0.26) * mix(1.0, 0.6, edge);
        let in_low = 1.0 - smoothstep(low - aa, low + aa, d);
        let in_mid = 1.0 - smoothstep(mid - aa, mid + aa, d);
        let in_high = 1.0 - smoothstep(high * 0.85 - aa, high * 0.85 + aa, d);
        color = mix(color, blue * mix(1.0, 0.62, d / max(low, 0.001)), in_low);
        color = mix(color, amber * mix(1.0, 0.7, d / max(mid, 0.001)), in_mid * 0.92);
        color = mix(color, white, in_high * 0.95);
    } else {
        // Spectrum: the hue says where the energy is (red bass, green mids, blue
        // highs), the height how loud it is. Shaded darker towards the outer edge,
        // with a light core where the highs reach.
        // Weights favour the strongest band, so mixes stay saturated, not pastel.
        let wl = pow(low, 2.5);
        let wm = pow(mid, 2.5);
        let wh = pow(high, 2.5);
        let total = wl + wm + wh + 0.0001;
        var hue = (wl * vec3(1.0, 0.1, 0.03) + wm * vec3(0.25, 0.95, 0.12)
            + wh * vec3(0.15, 0.45, 1.0)) / total;
        hue = hue / max(max(hue.r, hue.g), max(hue.b, 0.001));
        let edge = d / max(peak, 0.001);
        color = hue * mix(1.0, 0.35, edge * edge);
        if (d <= high * 0.45) {
            color = mix(color, vec3(1.0), 0.3);
        }
    }
    return vec4(color * view.brightness, 1.0);
}
