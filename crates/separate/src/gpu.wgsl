// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

// The network's operations. Channels are packed four to a vec4 ("groups") and come last
// in memory. Every entry point has one invocation per block of output, numbered in one
// dimension; those past the end do nothing.

struct Params {
    // Positions along the sequence, in and out, and how many sequences.
    seq_in: u32, seq_out: u32, batch: u32,
    // The convolution: steps along the sequence, and across sequences.
    steps: u32, stride: u32, dilation: u32, padding: u32, across: u32,
    // Groups in and out.
    groups_in: u32, groups_out: u32,
    // Position of (sequence b, step s): s * in_seq + b * in_batch, in rows.
    in_seq: u32, in_batch: u32, out_seq: u32, out_batch: u32,
    // Groups from one row to the next, and of the first.
    in_row: u32, in_first: u32, out_row: u32, out_first: u32,
    // Weight of input k to output group g: g * weight_out + k * weight_in + weight_first.
    weight_out: u32, weight_in: u32, weight_first: u32,
    // 1: GELU afterwards.
    gelu: u32,
    // For the rest: a count and a scale.
    count: u32, scale: f32,
    // Groups across a workgroup's tile; it is 64 / this blocks of rows high.
    tile: u32, unused0: u32, unused1: u32, unused2: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> x: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> y: array<vec4f>;
@group(0) @binding(3) var<storage, read> w: array<vec4f>;
@group(0) @binding(4) var<storage, read> b: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> stats: array<vec2f>;
@group(0) @binding(6) var<storage, read> finer: array<vec2f>;

struct Place { group: u32, block: u32, batch: u32 }

// Which output an invocation does: one of groups_out groups, of `blocks` blocks of rows,
// of the sequences.
fn place(workgroup: u32, local: u32, groups: u32, blocks: u32) -> Place {
    let across = (groups + p.tile - 1u) / p.tile;
    let high = 64u / p.tile;
    let down = (blocks + high - 1u) / high;
    let rest = workgroup / across;
    return Place(
        (workgroup % across) * p.tile + local % p.tile,
        (rest % down) * high + local / p.tile,
        rest / down,
    );
}

// The exact (erf) GELU: Abramowitz & Stegun 7.1.26, within 1.5e-7.
fn gelu(v: vec4f) -> vec4f {
    let z = abs(v) * 0.70710678;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let poly = t * (0.2548296 + t * (-0.28449674 + t * (1.4214137 + t * (-1.453152 + t * 1.0614054))));
    let tail = 0.5 * v * poly * exp(max(-z * z, vec4f(-60.0)));
    return select(tail, v - tail, v >= vec4f(0.0));
}

fn finished(v: vec4f) -> vec4f {
    if p.gelu == 1u {
        return gelu(v);
    }
    return v;
}

// Convolutions and matrix products: four steps of one output group per invocation.
@compute @workgroup_size(64)
fn convolve(
    @builtin(workgroup_id) id: vec3u,
    @builtin(local_invocation_index) local: u32,
) {
    let blocks = (p.seq_out + 3u) / 4u;
    let at_place = place(id.x, local, p.groups_out, blocks);
    let g = at_place.group;
    let first = at_place.block * 4u;
    let batch = at_place.batch;
    if g >= p.groups_out || at_place.block >= blocks || batch >= p.batch {
        return;
    }
    let bias = b[g];
    var a0 = bias;
    var a1 = bias;
    var a2 = bias;
    var a3 = bias;
    var wi = g * p.weight_out + p.weight_first;
    let per_step = p.groups_in * 4u * p.weight_in;
    for (var band = 0u; band < p.across; band++) {
        let source = i32(batch + band) - i32(p.across / 2u);
        if source < 0 || source >= i32(p.batch) {
            wi += per_step * p.steps;
            continue;
        }
        let start = u32(source) * p.in_batch;
        for (var s = 0u; s < p.steps; s++) {
            let r0 = i32(first * p.stride + s * p.dilation) - i32(p.padding);
            let r = vec4i(r0, r0 + i32(p.stride), r0 + 2 * i32(p.stride), r0 + 3 * i32(p.stride));
            let inside = (r >= vec4i(0)) & (r < vec4i(i32(p.seq_in)));
            if !any(inside) {
                wi += per_step;
                continue;
            }
            let row = vec4u(clamp(r, vec4i(0), vec4i(i32(p.seq_in) - 1)));
            let at = (row * p.in_seq + start) * p.in_row + p.in_first;
            let keep = select(vec4f(0.0), vec4f(1.0), inside);
            let k = p.weight_in;
            if all(inside) {
                for (var i = 0u; i < p.groups_in; i++) {
                    let m = mat4x4f(w[wi], w[wi + k], w[wi + 2u * k], w[wi + 3u * k]);
                    wi += 4u * k;
                    a0 += m * x[at.x + i];
                    a1 += m * x[at.y + i];
                    a2 += m * x[at.z + i];
                    a3 += m * x[at.w + i];
                }
            } else {
                for (var i = 0u; i < p.groups_in; i++) {
                    let m = mat4x4f(w[wi], w[wi + k], w[wi + 2u * k], w[wi + 3u * k]);
                    wi += 4u * k;
                    a0 += m * (x[at.x + i] * keep.x);
                    a1 += m * (x[at.y + i] * keep.y);
                    a2 += m * (x[at.z + i] * keep.z);
                    a3 += m * (x[at.w + i] * keep.w);
                }
            }
        }
    }
    let to = batch * p.out_batch;
    y[(first * p.out_seq + to) * p.out_row + p.out_first + g] = finished(a0);
    if first + 1u < p.seq_out {
        y[((first + 1u) * p.out_seq + to) * p.out_row + p.out_first + g] = finished(a1);
    }
    if first + 2u < p.seq_out {
        y[((first + 2u) * p.out_seq + to) * p.out_row + p.out_first + g] = finished(a2);
    }
    if first + 3u < p.seq_out {
        y[((first + 3u) * p.out_seq + to) * p.out_row + p.out_first + g] = finished(a3);
    }
}

// The same, for many groups: a workgroup first loads a tile of inputs (32 rows by 8
// groups) and one of weights (32 inputs by 8 output groups) into memory of its own, then
// multiplies them, and so on along the inputs.
var<workgroup> inputs: array<array<vec4f, 8>, 32>;
var<workgroup> factors: array<array<vec4f, 32>, 8>;

@compute @workgroup_size(64)
fn convolve_wide(
    @builtin(workgroup_id) id: vec3u,
    @builtin(local_invocation_index) local: u32,
) {
    let blocks = (p.seq_out + 3u) / 4u;
    let across = (p.groups_out + 7u) / 8u;
    let down = (blocks + 7u) / 8u;
    let group = (id.x % across) * 8u;
    let first_row = ((id.x / across) % down) * 32u;
    let batch = id.x / across / down;
    let own_group = local % 8u;
    let own_block = local / 8u;
    var bias = vec4f(0.0);
    if group + own_group < p.groups_out {
        bias = b[group + own_group];
    }
    var a0 = bias;
    var a1 = bias;
    var a2 = bias;
    var a3 = bias;
    let per_step = p.groups_in * 4u * p.weight_in;
    for (var band = 0u; band < p.across; band++) {
        let source = i32(batch + band) - i32(p.across / 2u);
        let band_there = source >= 0 && source < i32(p.batch);
        let start = u32(max(source, 0)) * p.in_batch;
        for (var s = 0u; s < p.steps; s++) {
            let weights = (band * p.steps + s) * per_step + p.weight_first;
            for (var first = 0u; first < p.groups_in; first += 8u) {
                for (var j = 0u; j < 4u; j++) {
                    let n = local * 4u + j;
                    // An input.
                    let i = first + n % 8u;
                    let r = i32((first_row + n / 8u) * p.stride + s * p.dilation) - i32(p.padding);
                    var v = vec4f(0.0);
                    if band_there && r >= 0 && r < i32(p.seq_in) && i < p.groups_in {
                        v = x[(u32(r) * p.in_seq + start) * p.in_row + p.in_first + i];
                    }
                    inputs[n / 8u][n % 8u] = v;
                    // A weight.
                    let g = group + n / 32u;
                    let k = first * 4u + n % 32u;
                    var f = vec4f(0.0);
                    if g < p.groups_out && k < p.groups_in * 4u {
                        f = w[g * p.weight_out + weights + k * p.weight_in];
                    }
                    factors[n / 32u][n % 32u] = f;
                }
                workgroupBarrier();
                for (var i = 0u; i < 8u; i++) {
                    let m = mat4x4f(
                        factors[own_group][i * 4u],
                        factors[own_group][i * 4u + 1u],
                        factors[own_group][i * 4u + 2u],
                        factors[own_group][i * 4u + 3u],
                    );
                    a0 += m * inputs[own_block * 4u][i];
                    a1 += m * inputs[own_block * 4u + 1u][i];
                    a2 += m * inputs[own_block * 4u + 2u][i];
                    a3 += m * inputs[own_block * 4u + 3u][i];
                }
                workgroupBarrier();
            }
        }
    }
    let g = group + own_group;
    if g >= p.groups_out {
        return;
    }
    let first = first_row + own_block * 4u;
    let to = batch * p.out_batch;
    let rows = array<vec4f, 4>(a0, a1, a2, a3);
    for (var j = 0u; j < 4u; j++) {
        if first + j < p.seq_out {
            y[((first + j) * p.out_seq + to) * p.out_row + p.out_first + g] = finished(rows[j]);
        }
    }
}

// Transposed convolutions with kernel 8 and stride 4. Output step n gets input step q
// through kernel step r, and q - 1 through r + 4, where n + padding = 4q + r. An
// invocation does four outputs with the same r, so the same weights.
@compute @workgroup_size(64)
fn upsample(
    @builtin(workgroup_id) id: vec3u,
    @builtin(local_invocation_index) local: u32,
) {
    // Values of q, in blocks of four.
    let blocks = ((p.seq_out + p.padding + 3u) / 4u + 3u) / 4u;
    let at_place = place(id.x, local, p.groups_out, blocks * 4u);
    let g = at_place.group;
    // Blocks with the same r next to each other, as they share weights.
    let r = at_place.block / blocks;
    let block = at_place.block % blocks;
    let batch = at_place.batch;
    if g >= p.groups_out || r >= 4u || batch >= p.batch {
        return;
    }
    let bias = b[g];
    var a0 = bias;
    var a1 = bias;
    var a2 = bias;
    var a3 = bias;
    let q0 = i32(block * 4u);
    let start = batch * p.in_batch;
    for (var part = 0u; part < 2u; part++) {
        let q = vec4i(q0, q0 + 1, q0 + 2, q0 + 3) - i32(part);
        let inside = (q >= vec4i(0)) & (q < vec4i(i32(p.seq_in)));
        let row = vec4u(clamp(q, vec4i(0), vec4i(i32(p.seq_in) - 1)));
        let at = (row * p.in_seq + start) * p.in_row;
        let keep = select(vec4f(0.0), vec4f(1.0), inside);
        var wi = g * p.weight_out + (r + part * 4u) * p.groups_in * 4u;
        for (var i = 0u; i < p.groups_in; i++) {
            let m = mat4x4f(w[wi], w[wi + 1u], w[wi + 2u], w[wi + 3u]);
            wi += 4u;
            a0 += m * (x[at.x + i] * keep.x);
            a1 += m * (x[at.y + i] * keep.y);
            a2 += m * (x[at.z + i] * keep.z);
            a3 += m * (x[at.w + i] * keep.w);
        }
    }
    let n0 = q0 * 4 + i32(r) - i32(p.padding);
    let n = vec4i(n0, n0 + 4, n0 + 8, n0 + 12);
    let inside = (n >= vec4i(0)) & (n < vec4i(i32(p.seq_out)));
    let to = (vec4u(max(n, vec4i(0))) * p.out_seq + batch * p.out_batch) * p.out_row + g;
    if inside.x { y[to.x] = finished(a0); }
    if inside.y { y[to.y] = finished(a1); }
    if inside.z { y[to.z] = finished(a2); }
    if inside.w { y[to.w] = finished(a3); }
}

// Attention scores of one head: rows of x against rows of w, 4x4 per invocation.
@compute @workgroup_size(64)
fn scores(
    @builtin(workgroup_id) id: vec3u,
    @builtin(local_invocation_index) local: u32,
) {
    let across = p.seq_in / 4u;
    let at_place = place(id.x, local, across, p.seq_out / 4u);
    let column = at_place.group;
    let row = at_place.block * 4u;
    if column >= across || row >= p.seq_out {
        return;
    }
    let q = row * p.in_row + p.in_first;
    let k = column * 4u * p.in_row + p.in_first;
    var a0 = vec4f(0.0);
    var a1 = vec4f(0.0);
    var a2 = vec4f(0.0);
    var a3 = vec4f(0.0);
    for (var i = 0u; i < p.groups_in; i++) {
        // A query times this is the query against each key.
        let m = mat4x4f(
            w[k + i],
            w[k + p.in_row + i],
            w[k + 2u * p.in_row + i],
            w[k + 3u * p.in_row + i],
        );
        a0 += x[q + i] * m;
        a1 += x[q + p.in_row + i] * m;
        a2 += x[q + 2u * p.in_row + i] * m;
        a3 += x[q + 3u * p.in_row + i] * m;
    }
    y[row * across + column] = a0 * p.scale;
    y[(row + 1u) * across + column] = a1 * p.scale;
    y[(row + 2u) * across + column] = a2 * p.scale;
    y[(row + 3u) * across + column] = a3 * p.scale;
}

// The same with tiles, as convolve_wide. The keys' tile is 32 rows by 8 groups too.
@compute @workgroup_size(64)
fn scores_wide(
    @builtin(workgroup_id) id: vec3u,
    @builtin(local_invocation_index) local: u32,
) {
    let across = p.seq_in / 4u;
    let tiles = (across + 7u) / 8u;
    let column = (id.x % tiles) * 8u;
    let first_row = (id.x / tiles) * 32u;
    let own_column = local % 8u;
    let own_block = local / 8u;
    var a0 = vec4f(0.0);
    var a1 = vec4f(0.0);
    var a2 = vec4f(0.0);
    var a3 = vec4f(0.0);
    for (var first = 0u; first < p.groups_in; first += 8u) {
        for (var j = 0u; j < 4u; j++) {
            let n = local * 4u + j;
            let i = first + n % 8u;
            let row = first_row + n / 8u;
            let key = column * 4u + n / 8u;
            var v = vec4f(0.0);
            if row < p.seq_out && i < p.groups_in {
                v = x[row * p.in_row + p.in_first + i];
            }
            inputs[n / 8u][n % 8u] = v;
            var f = vec4f(0.0);
            if key < p.seq_in && i < p.groups_in {
                f = w[key * p.in_row + p.in_first + i];
            }
            factors[n % 8u][n / 8u] = f;
        }
        workgroupBarrier();
        for (var i = 0u; i < 8u; i++) {
            let m = mat4x4f(
                factors[i][own_column * 4u],
                factors[i][own_column * 4u + 1u],
                factors[i][own_column * 4u + 2u],
                factors[i][own_column * 4u + 3u],
            );
            a0 += inputs[own_block * 4u][i] * m;
            a1 += inputs[own_block * 4u + 1u][i] * m;
            a2 += inputs[own_block * 4u + 2u][i] * m;
            a3 += inputs[own_block * 4u + 3u][i] * m;
        }
        workgroupBarrier();
    }
    let g = column + own_column;
    let first = first_row + own_block * 4u;
    if g >= across || first >= p.seq_out {
        return;
    }
    y[first * across + g] = a0 * p.scale;
    y[(first + 1u) * across + g] = a1 * p.scale;
    y[(first + 2u) * across + g] = a2 * p.scale;
    y[(first + 3u) * across + g] = a3 * p.scale;
}

// Softmax of each row of y, a row per invocation.
@compute @workgroup_size(64)
fn softmax(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= p.seq_out {
        return;
    }
    let across = p.seq_in / 4u;
    let start = id.x * across;
    var top = vec4f(-1e30);
    for (var i = 0u; i < across; i++) {
        top = max(top, y[start + i]);
    }
    let most = max(max(top.x, top.y), max(top.z, top.w));
    var total = vec4f(0.0);
    for (var i = 0u; i < across; i++) {
        let v = exp(max(y[start + i] - most, vec4f(-60.0)));
        y[start + i] = v;
        total += v;
    }
    let scale = 1.0 / (total.x + total.y + total.z + total.w);
    for (var i = 0u; i < across; i++) {
        y[start + i] *= scale;
    }
}

// A GLU added on: y += w * first half of x * sigmoid(second half). With count 1, set
// instead of added.
@compute @workgroup_size(64)
fn glu(@builtin(global_invocation_id) id: vec3u) {
    let g = id.x % p.groups_out;
    let row = id.x / p.groups_out;
    if row >= p.seq_out {
        return;
    }
    let source = row * p.groups_out * 2u;
    let gate = 1.0 / (1.0 + exp(clamp(-x[source + p.groups_out + g], vec4f(-60.0), vec4f(60.0))));
    let v = x[source + g] * gate * w[g];
    let to = row * p.groups_out + g;
    if p.count == 1u {
        y[to] = v;
    } else {
        y[to] += v;
    }
}

// y += x
@compute @workgroup_size(64)
fn add(@builtin(global_invocation_id) id: vec3u) {
    if id.x < p.count {
        y[id.x] += x[id.x];
    }
}

// y = x
@compute @workgroup_size(64)
fn copy(@builtin(global_invocation_id) id: vec3u) {
    if id.x < p.count {
        y[id.x] = x[id.x];
    }
}

// y += x * w, w a group per channel group.
@compute @workgroup_size(64)
fn add_scaled(@builtin(global_invocation_id) id: vec3u) {
    if id.x < p.count {
        y[id.x] += x[id.x] * w[id.x % p.groups_out];
    }
}

// y += x, where x has one row per sequence.
@compute @workgroup_size(64)
fn add_rows(@builtin(global_invocation_id) id: vec3u) {
    if id.x < p.count {
        let row = id.x / p.groups_out;
        y[id.x] += x[(row / p.seq_out) * p.groups_out + id.x % p.groups_out] * p.scale;
    }
}

// Sums and sums of squares of runs of 256 groups of x; seq_in groups per sequence.
@compute @workgroup_size(64)
fn sums(@builtin(global_invocation_id) id: vec3u) {
    let runs = (p.seq_in + 255u) / 256u;
    let batch = id.x / runs;
    if batch >= p.batch {
        return;
    }
    let first = (id.x % runs) * 256u;
    let last = min(first + 256u, p.seq_in);
    var total = vec4f(0.0);
    var squares = vec4f(0.0);
    for (var i = first; i < last; i++) {
        let v = x[batch * p.seq_in + i];
        total += v;
        squares += v * v;
    }
    let one = vec4f(1.0);
    stats[id.x] = vec2f(dot(total, one), dot(squares, one));
}

// Adds up runs of 64 of the sums before.
@compute @workgroup_size(64)
fn sums_again(@builtin(global_invocation_id) id: vec3u) {
    let runs = (p.seq_in + 63u) / 64u;
    let batch = id.x / runs;
    if batch >= p.batch {
        return;
    }
    let first = (id.x % runs) * 64u;
    let last = min(first + 64u, p.seq_in);
    var total = vec2f(0.0);
    for (var i = first; i < last; i++) {
        total += finer[batch * p.seq_in + i];
    }
    stats[id.x] = total;
}

// Normalises y by its sequence's sums, then weight w and bias b per channel. scale: the
// values in a sequence.
@compute @workgroup_size(64)
fn normalise(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= p.count {
        return;
    }
    let s = finer[id.x / p.seq_in];
    let mean = s.x / p.scale;
    let variance = max(s.y / p.scale - mean * mean, 0.0);
    let g = id.x % p.groups_out;
    y[id.x] = finished((y[id.x] - mean) / sqrt(variance + 1e-5) * w[g] + b[g]);
}

// Normalises each row of x on its own into y, a row per invocation.
@compute @workgroup_size(64)
fn normalise_rows(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= p.seq_out {
        return;
    }
    let start = id.x * p.groups_out;
    var total = vec4f(0.0);
    var squares = vec4f(0.0);
    for (var i = 0u; i < p.groups_out; i++) {
        let v = x[start + i];
        total += v;
        squares += v * v;
    }
    let one = vec4f(1.0);
    let n = f32(p.groups_out * 4u);
    let mean = dot(total, one) / n;
    let variance = max(dot(squares, one) / n - mean * mean, 0.0);
    let scale = 1.0 / sqrt(variance + 1e-5);
    for (var i = 0u; i < p.groups_out; i++) {
        y[start + i] = (x[start + i] - mean) * scale * w[i] + b[i];
    }
}
