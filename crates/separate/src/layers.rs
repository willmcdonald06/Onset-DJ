// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The network's layers.
//!
//! Everything is laid out channels last. The time branch is `[time][channel]`; the
//! frequency branch is `[band][time][channel]`, so that the part of a layer that works
//! along time sees each band as a sequence of its own. A convolution's window over
//! `kernel` steps is then one contiguous run of memory, and a whole chunk of steps is a
//! single matrix product with nothing copied.

use rayon::prelude::*;

use crate::Error;
use crate::buffer::Buffer;
use crate::math::{self, Matrix, multiply};
use crate::weights::Weights;

/// Steps handled as one piece of work.
const CHUNK: usize = 256;
/// Rows of an attention matrix worked out at a time (each is thousands of columns).
const ATTENTION_CHUNK: usize = 32;
const EPSILON: f32 = 1e-5;

/// A convolution's weights, as one matrix per kernel step: `[out][step][in]`.
pub struct Kernel {
    pub input: usize,
    pub output: usize,
    pub steps: usize,
    pub weight: Vec<f32>,
    pub bias: Vec<f32>,
}

impl Kernel {
    /// From a convolution's `[out, in, step]` weights.
    pub fn read(
        w: &Weights,
        name: &str,
        input: usize,
        output: usize,
        steps: usize,
    ) -> Result<Self, Error> {
        let weight = w.get(&format!("{name}.weight"), &[output, input, steps])?;
        let mut by_step = vec![0.0; weight.len()];
        for o in 0..output {
            for i in 0..input {
                for s in 0..steps {
                    by_step[(o * steps + s) * input + i] = weight[(o * input + i) * steps + s];
                }
            }
        }
        Ok(Self {
            input,
            output,
            steps,
            weight: by_step,
            bias: w.get(&format!("{name}.bias"), &[output])?,
        })
    }

    /// From a transposed convolution's `[in, out, step]` weights.
    pub fn read_transposed(
        w: &Weights,
        name: &str,
        input: usize,
        output: usize,
        steps: usize,
    ) -> Result<Self, Error> {
        let weight = w.get(&format!("{name}.weight"), &[input, output, steps])?;
        let mut by_step = vec![0.0; weight.len()];
        for i in 0..input {
            for o in 0..output {
                for s in 0..steps {
                    by_step[(o * steps + s) * input + i] = weight[(i * output + o) * steps + s];
                }
            }
        }
        Ok(Self {
            input,
            output,
            steps,
            weight: by_step,
            bias: w.get(&format!("{name}.bias"), &[output])?,
        })
    }

    /// The (transposed) weights from step `s` on, as the right-hand side of a product
    /// with rows of inputs.
    fn steps_from(&self, s: usize) -> Matrix<'_> {
        Matrix {
            data: &self.weight[s * self.input..],
            rows: 1,
            columns: self.steps * self.input,
        }
    }

    fn fill_bias(&self, out: &mut [f32]) {
        for row in out.chunks_exact_mut(self.output) {
            row.copy_from_slice(&self.bias);
        }
    }

    /// Every step's window at once: `out` row `r` sees `x` rows `r · stride ..+ steps`.
    fn product(&self, x: &[f32], rows: usize, stride: usize, out: &mut [f32]) {
        let x = Matrix {
            data: x,
            rows: stride * self.input,
            columns: 1,
        };
        let k = self.steps * self.input;
        multiply(
            rows,
            k,
            self.output,
            x,
            self.steps_from(0),
            out,
            self.output,
        );
    }
}

/// A convolution along a sequence.
struct Conv {
    kernel: Kernel,
    stride: usize,
    dilation: usize,
    padding: usize,
}

impl Conv {
    fn read(
        w: &Weights,
        name: &str,
        input: usize,
        output: usize,
        steps: usize,
        dilation: usize,
    ) -> Result<Self, Error> {
        Ok(Self {
            kernel: Kernel::read(w, name, input, output, steps)?,
            stride: 1,
            dilation,
            padding: dilation * (steps / 2),
        })
    }

    /// A downsampling convolution: kernel 8, stride 4, padding 2.
    fn down(w: &Weights, name: &str, input: usize, output: usize) -> Result<Self, Error> {
        Ok(Self {
            kernel: Kernel::read(w, name, input, output, 8)?,
            stride: 4,
            dilation: 1,
            padding: 2,
        })
    }

    /// `x` is zero beyond its ends.
    fn run(&self, x: &[f32]) -> Buffer {
        let c = self.kernel.input;
        let length = x.len() / c;
        let span = self.dilation * (self.kernel.steps - 1) + 1;
        let frames = (length + 2 * self.padding - span) / self.stride + 1;
        let mut out = Buffer::zeros(frames * self.kernel.output);
        out.par_chunks_mut(CHUNK * self.kernel.output)
            .enumerate()
            .for_each(|(i, out)| {
                self.kernel.fill_bias(out);
                let rows = out.len() / self.kernel.output;
                // The input rows this chunk sees, which may start before 0.
                let start = (i * CHUNK * self.stride) as isize - self.padding as isize;
                let needed = (rows - 1) * self.stride + span;
                let end = start + needed as isize;
                if start >= 0 && end <= length as isize {
                    self.chunk(&x[start as usize * c..end as usize * c], rows, out);
                    return;
                }
                let from = start.max(0);
                let to = end.min(length as isize).max(from);
                let mut padded = Buffer::zeros(needed * c);
                let at = (from - start) as usize * c;
                let seen = &x[from as usize * c..to as usize * c];
                padded[at..at + seen.len()].copy_from_slice(seen);
                self.chunk(&padded, rows, out);
            });
        out
    }

    fn chunk(&self, x: &[f32], rows: usize, out: &mut [f32]) {
        if self.dilation == 1 {
            self.kernel.product(x, rows, self.stride, out);
            return;
        }
        let c = self.kernel.input;
        for s in 0..self.kernel.steps {
            let x = Matrix {
                data: &x[s * self.dilation * c..],
                rows: self.stride * c,
                columns: 1,
            };
            let (n, w) = (self.kernel.output, self.kernel.steps_from(s));
            multiply(rows, c, n, x, w, out, n);
        }
    }
}

/// Group normalisation over a whole sequence (one group), with a weight and bias per
/// channel.
struct SequenceNorm {
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl SequenceNorm {
    fn read(w: &Weights, name: &str, channels: usize) -> Result<Self, Error> {
        Ok(Self {
            weight: w.get(&format!("{name}.weight"), &[channels])?,
            bias: w.get(&format!("{name}.bias"), &[channels])?,
        })
    }

    fn run(&self, x: &mut [f32]) {
        let c = self.weight.len();
        let (sum, squares) = x
            .par_chunks(CHUNK * c)
            .map(math::sums)
            .reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        let n = x.len() as f64;
        let mean = sum / n;
        let variance = (squares / n - mean * mean).max(0.0);
        let scale = (1.0 / (variance + f64::from(EPSILON)).sqrt()) as f32;
        x.par_chunks_mut(CHUNK * c).for_each(|chunk| {
            for row in chunk.chunks_exact_mut(c) {
                math::normalise(row, mean as f32, scale, &self.weight, &self.bias);
            }
        });
    }
}

/// Layer normalisation: each step on its own.
struct StepNorm(SequenceNorm);

impl StepNorm {
    fn read(w: &Weights, name: &str, channels: usize) -> Result<Self, Error> {
        Ok(Self(SequenceNorm::read(w, name, channels)?))
    }

    fn run(&self, x: &[f32]) -> Buffer {
        let (weight, bias) = (&self.0.weight, &self.0.bias);
        let c = weight.len();
        let mut out = Buffer::copy(x);
        out.par_chunks_mut(CHUNK * c).for_each(|chunk| {
            for row in chunk.chunks_exact_mut(c) {
                let (sum, squares) = math::sums(row);
                let mean = sum / c as f64;
                let variance = (squares / c as f64 - mean * mean).max(0.0);
                let scale = (1.0 / (variance + f64::from(EPSILON)).sqrt()) as f32;
                math::normalise(row, mean as f32, scale, weight, bias);
            }
        });
        out
    }
}

/// `x` through a GLU: half the channels.
fn glu(x: &[f32], channels: usize) -> Buffer {
    let half = channels / 2;
    let ones = vec![1.0; half];
    let mut out = Buffer::zeros(x.len() / 2);
    out.par_chunks_mut(CHUNK * half)
        .zip(x.par_chunks(CHUNK * channels))
        .for_each(|(out, x)| {
            for (out, x) in out.chunks_exact_mut(half).zip(x.chunks_exact(channels)) {
                math::glu_add(x, &ones, out);
            }
        });
    out
}

fn gelu(x: &mut [f32]) {
    x.par_chunks_mut(CHUNK * 64).for_each(math::gelu);
}

fn add(out: &mut [f32], x: &[f32]) {
    assert_eq!(out.len(), x.len());
    out.par_chunks_mut(CHUNK * 64)
        .zip(x.par_chunks(CHUNK * 64))
        .for_each(|(out, x)| math::add(out, x));
}

/// The residual branch in every encoder and decoder layer: two dilated convolutions
/// through a narrow waist.
struct Residual {
    layers: Vec<ResidualLayer>,
    channels: usize,
}

struct ResidualLayer {
    narrow: Conv,
    norm: SequenceNorm,
    widen: Conv,
    widen_norm: SequenceNorm,
    scale: Vec<f32>,
}

impl Residual {
    fn read(w: &Weights, name: &str, channels: usize) -> Result<Self, Error> {
        let hidden = channels / 8;
        let layers = (0..2)
            .map(|d| {
                let name = format!("{name}.layers.{d}");
                Ok(ResidualLayer {
                    narrow: Conv::read(w, &format!("{name}.0"), channels, hidden, 3, 1 << d)?,
                    norm: SequenceNorm::read(w, &format!("{name}.1"), hidden)?,
                    widen: Conv::read(w, &format!("{name}.3"), hidden, 2 * channels, 1, 1)?,
                    widen_norm: SequenceNorm::read(w, &format!("{name}.4"), 2 * channels)?,
                    scale: w.get(&format!("{name}.6.scale"), &[channels])?,
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self { layers, channels })
    }

    /// Add the branch to one sequence.
    fn run(&self, x: &mut [f32]) {
        let c = self.channels;
        for layer in &self.layers {
            let mut y = layer.narrow.run(x);
            layer.norm.run(&mut y);
            gelu(&mut y);
            let mut y = layer.widen.run(&y);
            layer.widen_norm.run(&mut y);
            x.par_chunks_mut(CHUNK * c)
                .zip(y.par_chunks(CHUNK * 2 * c))
                .for_each(|(x, y)| {
                    for (x, y) in x.chunks_exact_mut(c).zip(y.chunks_exact(2 * c)) {
                        math::glu_add(y, &layer.scale, x);
                    }
                });
        }
    }
}

/// An encoder layer of the time branch: a quarter the steps, more channels.
pub struct TimeEncoder {
    conv: Conv,
    residual: Residual,
    rewrite: Conv,
}

impl TimeEncoder {
    pub fn read(w: &Weights, i: usize, input: usize, output: usize) -> Result<Self, Error> {
        let name = format!("tencoder.{i}");
        Ok(Self {
            conv: Conv::down(w, &format!("{name}.conv"), input, output)?,
            residual: Residual::read(w, &format!("{name}.dconv"), output)?,
            rewrite: Conv::read(w, &format!("{name}.rewrite"), output, 2 * output, 1, 1)?,
        })
    }

    pub fn run(&self, x: &[f32]) -> Buffer {
        // Whole multiples of the stride.
        let step = self.conv.kernel.input * self.conv.stride;
        let x = Buffer::padded(x, x.len().next_multiple_of(step));
        let mut y = self.conv.run(&x);
        gelu(&mut y);
        self.residual.run(&mut y);
        glu(&self.rewrite.run(&y), self.rewrite.kernel.output)
    }
}

/// A decoder layer of the time branch: undoes a [`TimeEncoder`].
pub struct TimeDecoder {
    rewrite: Conv,
    residual: Residual,
    up: Kernel,
    last: bool,
}

/// What a transposed convolution with kernel 8 and stride 4 cuts off each end.
pub const UP_PADDING: usize = 2;
pub const UP: usize = 4;

impl TimeDecoder {
    pub fn read(
        w: &Weights,
        i: usize,
        input: usize,
        output: usize,
        last: bool,
    ) -> Result<Self, Error> {
        let name = format!("tdecoder.{i}");
        Ok(Self {
            rewrite: Conv::read(w, &format!("{name}.rewrite"), input, 2 * input, 3, 1)?,
            residual: Residual::read(w, &format!("{name}.dconv"), input)?,
            up: Kernel::read_transposed(w, &format!("{name}.conv_tr"), input, output, 8)?,
            last,
        })
    }

    pub fn run(&self, mut x: Buffer, skip: &[f32], length: usize) -> Buffer {
        add(&mut x, skip);
        let y = self.rewrite.run(&x);
        drop(x);
        let mut y = glu(&y, self.rewrite.kernel.output);
        self.residual.run(&mut y);
        let mut z = self.upsample(&y, length);
        if !self.last {
            gelu(&mut z);
        }
        z
    }

    fn upsample(&self, x: &[f32], length: usize) -> Buffer {
        let (input, output) = (self.up.input, self.up.output);
        let steps = x.len() / input;
        let mut out = Buffer::zeros(length * output);
        // Output step `n` gets input step q through kernel step r and q − 1 through
        // r + 4, where n + padding = 4q + r.
        out.par_chunks_mut(CHUNK * UP * output)
            .enumerate()
            .for_each(|(i, out)| {
                self.up.fill_bias(out);
                let rows = out.len() / output;
                for r in 0..UP {
                    // The first row of this chunk with this r, and its q.
                    let first = (r + UP - UP_PADDING) % UP;
                    if first >= rows {
                        continue;
                    }
                    let q = (i * CHUNK * UP + first + UP_PADDING) / UP;
                    let count = (rows - first).div_ceil(UP);
                    let out = &mut out[first * output..];
                    for (step, back) in [(r, 0), (r + UP, 1)] {
                        // Input steps q − back .. + count, kept inside the input.
                        let skip = usize::from(q < back);
                        let from = q + skip - back;
                        if from >= steps || skip >= count {
                            continue;
                        }
                        let n = (count - skip).min(steps - from);
                        let x = Matrix {
                            data: &x[from * input..],
                            rows: input,
                            columns: 1,
                        };
                        multiply(
                            n,
                            input,
                            output,
                            x,
                            self.up.steps_from(step),
                            &mut out[skip * UP * output..],
                            UP * output,
                        );
                    }
                }
            });
        out
    }
}

/// An encoder layer of the frequency branch: a quarter the bands.
pub struct BandEncoder {
    conv: Kernel,
    residual: Residual,
    rewrite: Conv,
}

impl BandEncoder {
    pub fn read(w: &Weights, i: usize, input: usize, output: usize) -> Result<Self, Error> {
        let name = format!("encoder.{i}");
        Ok(Self {
            conv: Kernel::read(w, &format!("{name}.conv"), input, output, 8)?,
            residual: Residual::read(w, &format!("{name}.dconv"), output)?,
            rewrite: Conv::read(w, &format!("{name}.rewrite"), output, 2 * output, 1, 1)?,
        })
    }

    pub fn run(&self, x: &[f32], frames: usize) -> Buffer {
        let (input, output) = (self.conv.input, self.conv.output);
        let band = frames * input;
        let bands = x.len() / band;
        let mut out = Buffer::zeros(bands / UP * frames * output);
        out.par_chunks_mut(frames * output)
            .enumerate()
            .for_each(|(f, out)| {
                let mut y = Buffer::zeros(frames * output);
                self.conv.fill_bias(&mut y);
                for s in 0..self.conv.steps {
                    let Some(from) = (f * UP + s).checked_sub(UP_PADDING) else {
                        continue;
                    };
                    if from >= bands {
                        continue;
                    }
                    let x = Matrix {
                        data: &x[from * band..(from + 1) * band],
                        rows: input,
                        columns: 1,
                    };
                    let w = self.conv.steps_from(s);
                    multiply(frames, input, output, x, w, &mut y, output);
                }
                math::gelu(&mut y);
                self.residual.run(&mut y);
                out.copy_from_slice(&glu(&self.rewrite.run(&y), 2 * output));
            });
        out
    }
}

/// A decoder layer of the frequency branch: undoes a [`BandEncoder`].
pub struct BandDecoder {
    /// Kernel 3 along time, one for each of the band below, the band itself and the
    /// band above.
    rewrite: [Conv; 3],
    residual: Residual,
    up: Kernel,
    last: bool,
}

impl BandDecoder {
    pub fn read(
        w: &Weights,
        i: usize,
        input: usize,
        output: usize,
        last: bool,
    ) -> Result<Self, Error> {
        let name = format!("decoder.{i}");
        let weight = w.get(&format!("{name}.rewrite.weight"), &[2 * input, input, 3, 3])?;
        let bias = w.get(&format!("{name}.rewrite.bias"), &[2 * input])?;
        let rewrite = [0, 1, 2].map(|band| {
            let mut by_step = vec![0.0; 2 * input * input * 3];
            for o in 0..2 * input {
                for i in 0..input {
                    for s in 0..3 {
                        by_step[(o * 3 + s) * input + i] =
                            weight[((o * input + i) * 3 + band) * 3 + s];
                    }
                }
            }
            Conv {
                kernel: Kernel {
                    input,
                    output: 2 * input,
                    steps: 3,
                    weight: by_step,
                    bias: bias.clone(),
                },
                stride: 1,
                dilation: 1,
                padding: 1,
            }
        });
        Ok(Self {
            rewrite,
            residual: Residual::read(w, &format!("{name}.dconv"), input)?,
            up: Kernel::read_transposed(w, &format!("{name}.conv_tr"), input, output, 8)?,
            last,
        })
    }

    pub fn run(&self, mut x: Buffer, skip: &[f32], frames: usize) -> Buffer {
        add(&mut x, skip);
        let (input, output) = (self.up.input, self.up.output);
        let band = frames * input;
        let bands = x.len() / band;
        // Each band with a zero step before and after, so that the windows along time
        // need no other padding.
        let padded_band = (frames + 2) * input;
        let mut padded = Buffer::zeros(bands * padded_band);
        padded
            .par_chunks_mut(padded_band)
            .zip(x.par_chunks(band))
            .for_each(|(p, x)| p[input..input + band].copy_from_slice(x));
        x.par_chunks_mut(band).enumerate().for_each(|(f, y)| {
            let wide = &self.rewrite[1].kernel;
            let mut z = Buffer::zeros(frames * wide.output);
            wide.fill_bias(&mut z);
            for (s, conv) in self.rewrite.iter().enumerate() {
                let Some(from) = (f + s).checked_sub(1).filter(|b| *b < bands) else {
                    continue;
                };
                let x = &padded[from * padded_band..(from + 1) * padded_band];
                conv.kernel.product(x, frames, 1, &mut z);
            }
            y.copy_from_slice(&glu(&z, wide.output));
            self.residual.run(y);
        });
        drop(padded);

        let mut out = Buffer::zeros(bands * UP * frames * output);
        out.par_chunks_mut(frames * output)
            .enumerate()
            .for_each(|(n, out)| {
                self.up.fill_bias(out);
                let q = (n + UP_PADDING) / UP;
                let r = (n + UP_PADDING) % UP;
                for (step, back) in [(r, 0), (r + UP, 1)] {
                    let Some(from) = q.checked_sub(back).filter(|b| *b < bands) else {
                        continue;
                    };
                    let x = Matrix {
                        data: &x[from * band..(from + 1) * band],
                        rows: input,
                        columns: 1,
                    };
                    let w = self.up.steps_from(step);
                    multiply(frames, input, output, x, w, out, output);
                }
                if !self.last {
                    math::gelu(out);
                }
            });
        out
    }
}

/// A 1×1 convolution, which is the same product at every step of every band.
pub struct Project(Conv);

impl Project {
    pub fn read(w: &Weights, name: &str, input: usize, output: usize) -> Result<Self, Error> {
        Ok(Self(Conv::read(w, name, input, output, 1, 1)?))
    }

    pub fn run(&self, x: &[f32]) -> Buffer {
        self.0.run(x)
    }
}

/// Multi-head attention and a feed-forward block, over a sequence of tokens. With
/// `memory`, attends to another sequence (cross-attention).
pub struct Attention {
    norm_query: StepNorm,
    norm_memory: Option<StepNorm>,
    norm_forward: StepNorm,
    norm_out: SequenceNorm,
    project: Kernel,
    project_out: Kernel,
    widen: Kernel,
    narrow: Kernel,
    scale_attention: Vec<f32>,
    scale_forward: Vec<f32>,
    size: usize,
}

pub const HEADS: usize = 8;

/// Which tokens to attend to: all those of one in `stride` frames.
#[derive(Clone, Copy)]
pub struct Keys {
    pub per_frame: usize,
    pub stride: usize,
}

impl Keys {
    fn pick(self, tokens: Buffer, size: usize) -> Buffer {
        if self.stride == 1 {
            return tokens;
        }
        let frame = self.per_frame * size;
        let frames = tokens.len() / frame;
        let mut out = Buffer::zeros(frames.div_ceil(self.stride) * frame);
        for (out, from) in out
            .chunks_exact_mut(frame)
            .zip(tokens.chunks_exact(frame).step_by(self.stride))
        {
            out.copy_from_slice(from);
        }
        out
    }
}

impl Attention {
    pub fn read(w: &Weights, name: &str, size: usize, cross: bool) -> Result<Self, Error> {
        let (attention, norm_memory, norm_forward) = match cross {
            true => (
                "cross_attn",
                Some(StepNorm::read(w, &format!("{name}.norm2"), size)?),
                "norm3",
            ),
            false => ("self_attn", None, "norm2"),
        };
        let attention = format!("{name}.{attention}");
        Ok(Self {
            norm_query: StepNorm::read(w, &format!("{name}.norm1"), size)?,
            norm_memory,
            norm_forward: StepNorm::read(w, &format!("{name}.{norm_forward}"), size)?,
            norm_out: SequenceNorm::read(w, &format!("{name}.norm_out"), size)?,
            project: Kernel {
                input: size,
                output: 3 * size,
                steps: 1,
                weight: w.get(&format!("{attention}.in_proj_weight"), &[3 * size, size])?,
                bias: w.get(&format!("{attention}.in_proj_bias"), &[3 * size])?,
            },
            project_out: Kernel::read(w, &format!("{attention}.out_proj"), size, size, 1)?,
            widen: Kernel::read(w, &format!("{name}.linear1"), size, 4 * size, 1)?,
            narrow: Kernel::read(w, &format!("{name}.linear2"), 4 * size, size, 1)?,
            scale_attention: w.get(&format!("{name}.gamma_1.scale"), &[size])?,
            scale_forward: w.get(&format!("{name}.gamma_2.scale"), &[size])?,
            size,
        })
    }

    pub fn is_cross(&self) -> bool {
        self.norm_memory.is_some()
    }

    /// `keys`: which tokens to attend to, if not all.
    pub fn run(&self, x: &[f32], memory: Option<&[f32]>, keys: Option<Keys>) -> Buffer {
        let size = self.size;
        let head = size / HEADS;
        let query = self.norm_query.run(x);
        let memory = match (&self.norm_memory, memory) {
            (Some(norm), Some(memory)) => norm.run(memory),
            _ => query.clone(),
        };
        let q = self.projected(&query, 0);
        let memory = match keys {
            Some(keys) => keys.pick(memory, size),
            None => memory,
        };
        let k = self.projected(&memory, 1);
        let v = self.projected(&memory, 2);
        let tokens = memory.len() / size;
        let scale = 1.0 / (head as f32).sqrt();

        let mut out = Buffer::copy(x);
        out.par_chunks_mut(ATTENTION_CHUNK * size)
            .zip(q.par_chunks(ATTENTION_CHUNK * size))
            .for_each(|(out, q)| {
                let rows = q.len() / size;
                let mut scores = Buffer::zeros(rows * tokens);
                let mut mixed = Buffer::zeros(rows * size);
                for h in 0..HEADS {
                    let at = h * head;
                    scores.fill(0.0);
                    let queries = Matrix {
                        data: &q[at..],
                        rows: size,
                        columns: 1,
                    };
                    let keys = Matrix {
                        data: &k[at..],
                        rows: 1,
                        columns: size,
                    };
                    multiply(rows, head, tokens, queries, keys, &mut scores, tokens);
                    for row in scores.chunks_exact_mut(tokens) {
                        for s in row.iter_mut() {
                            *s *= scale;
                        }
                        math::softmax(row);
                    }
                    let weights = Matrix {
                        data: &scores,
                        rows: tokens,
                        columns: 1,
                    };
                    let values = Matrix {
                        data: &v[at..],
                        rows: size,
                        columns: 1,
                    };
                    multiply(rows, tokens, head, weights, values, &mut mixed[at..], size);
                }
                let mut y = Buffer::zeros(rows * size);
                self.project_out.fill_bias(&mut y);
                self.project_out.product(&mixed, rows, 1, &mut y);
                for (out, y) in out.chunks_exact_mut(size).zip(y.chunks_exact(size)) {
                    math::add_scaled(out, y, &self.scale_attention);
                }
            });

        let forward = self.norm_forward.run(&out);
        out.par_chunks_mut(CHUNK * size)
            .zip(forward.par_chunks(CHUNK * size))
            .for_each(|(out, x)| {
                let rows = x.len() / size;
                let mut wide = Buffer::zeros(rows * self.widen.output);
                self.widen.fill_bias(&mut wide);
                self.widen.product(x, rows, 1, &mut wide);
                math::gelu(&mut wide);
                let mut y = Buffer::zeros(rows * size);
                self.narrow.fill_bias(&mut y);
                self.narrow.product(&wide, rows, 1, &mut y);
                for (out, y) in out.chunks_exact_mut(size).zip(y.chunks_exact(size)) {
                    math::add_scaled(out, y, &self.scale_forward);
                }
            });
        self.norm_out.run(&mut out);
        out
    }

    /// Queries (0), keys (1) or values (2) for a sequence.
    fn projected(&self, x: &[f32], part: usize) -> Buffer {
        let size = self.size;
        let weights = Matrix {
            data: &self.project.weight[part * size * size..(part + 1) * size * size],
            rows: 1,
            columns: size,
        };
        let bias = &self.project.bias[part * size..(part + 1) * size];
        let mut out = Buffer::zeros(x.len());
        out.par_chunks_mut(CHUNK * size)
            .zip(x.par_chunks(CHUNK * size))
            .for_each(|(out, x)| {
                for row in out.chunks_exact_mut(size) {
                    row.copy_from_slice(bias);
                }
                let x_rows = Matrix {
                    data: x,
                    rows: size,
                    columns: 1,
                };
                multiply(x.len() / size, size, size, x_rows, weights, out, size);
            });
        out
    }
}

/// Layer normalisation on its own (at the transformer's way in).
pub struct TokenNorm(StepNorm);

impl TokenNorm {
    pub fn read(w: &Weights, name: &str, size: usize) -> Result<Self, Error> {
        Ok(Self(StepNorm::read(w, name, size)?))
    }

    pub fn run(&self, x: &[f32]) -> Buffer {
        self.0.run(x)
    }
}
