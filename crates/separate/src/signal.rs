// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! What goes on around the network: a segment's spectrogram and waveform, brought to a
//! standard level, and the stems' turned back into sound. Always on the CPU.

use std::sync::Arc;

use rayon::prelude::*;
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::buffer::Buffer;
use crate::{SEGMENT, STEMS};

const FFT: usize = 4096;
const HOP: usize = 1024;
/// Spectrogram frames in a segment.
pub const FRAMES: usize = SEGMENT.div_ceil(HOP);
/// The top bin is dropped.
pub const BANDS: usize = FFT / 2;
/// How far before the segment the first frame starts.
const LEAD: usize = HOP / 2 * 3;
/// Spectrogram channels: real and imaginary, left and right.
pub const PARTS: usize = 4;

pub struct Signal {
    window: Vec<f32>,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
}

/// A segment, ready for the network.
pub struct Prepared {
    /// `[band][frame][part]`
    pub bands: Buffer,
    /// `[step][channel]`
    pub time: Buffer,
    pub levels: Levels,
}

/// The mean and standard deviation of the bands and of the waveform.
#[derive(Clone, Copy)]
pub struct Levels {
    bands: (f32, f32),
    time: (f32, f32),
}

impl Signal {
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        Self {
            window: (0..FFT)
                .map(|i| {
                    let phase = std::f64::consts::TAU * i as f64 / FFT as f64;
                    (0.5 - 0.5 * phase.cos()) as f32
                })
                .collect(),
            forward: planner.plan_fft_forward(FFT),
            inverse: planner.plan_fft_inverse(FFT),
        }
    }

    /// `mix`: [`SEGMENT`] frames of interleaved stereo.
    pub fn prepare(&self, mix: &[f32]) -> Prepared {
        assert_eq!(mix.len(), SEGMENT * 2);
        let mut bands = self.spectrogram(mix);
        let mut time = Buffer::copy(mix);
        let levels = Levels {
            bands: standardise(&mut bands),
            time: standardise(&mut time),
        };
        Prepared {
            bands,
            time,
            levels,
        }
    }

    /// The network's output (`[band][frame][stem][part]`, or frame first, and
    /// `[step][stem][channel]`) as sound: `[frame][stem][channel]`.
    pub fn finish(
        &self,
        bands: &[f32],
        by_frame: bool,
        mut time: Buffer,
        levels: Levels,
    ) -> Buffer {
        let (mean, deviation) = levels.time;
        time.par_chunks_mut(1 << 16)
            .for_each(|x| x.iter_mut().for_each(|v| *v = *v * deviation + mean));
        let (mean, deviation) = levels.bands;
        self.add_waveforms(bands, by_frame, deviation, mean, &mut time);
        time
    }

    /// `[band][frame][part]`.
    fn spectrogram(&self, mix: &[f32]) -> Buffer {
        let at = |i: isize, channel: usize| {
            // Mirrored past both ends.
            let last = SEGMENT as isize - 1;
            let i = i.abs();
            let i = match i > last {
                true => 2 * last - i,
                false => i,
            };
            mix[i as usize * 2 + channel]
        };
        let scale = 1.0 / (FFT as f32).sqrt();
        let spectra: Vec<[Vec<Complex<f32>>; 2]> = (0..FRAMES)
            .into_par_iter()
            .map(|frame| {
                let start = (frame * HOP) as isize - LEAD as isize;
                [0, 1].map(|channel| {
                    let mut input = self.forward.make_input_vec();
                    for (i, (v, w)) in input.iter_mut().zip(&self.window).enumerate() {
                        *v = at(start + i as isize, channel) * w * scale;
                    }
                    let mut output = self.forward.make_output_vec();
                    // Only fails for buffers of the wrong size.
                    let _ = self.forward.process(&mut input, &mut output);
                    output
                })
            })
            .collect();
        let mut out = Buffer::zeros(BANDS * FRAMES * PARTS);
        out.par_chunks_mut(FRAMES * PARTS)
            .enumerate()
            .for_each(|(band, out)| {
                for (parts, [left, right]) in out.chunks_exact_mut(PARTS).zip(&spectra) {
                    let (l, r) = (left[band], right[band]);
                    parts.copy_from_slice(&[l.re, l.im, r.re, r.im]);
                }
            });
        out
    }

    /// Turn the frequency branch's output back into sound and add it to `out`.
    fn add_waveforms(&self, x: &[f32], by_frame: bool, gain: f32, offset: f32, out: &mut [f32]) {
        let width = PARTS * STEMS;
        let (a_band, a_frame) = match by_frame {
            true => (width, BANDS * width),
            false => (FRAMES * width, width),
        };
        // The windows squared add up to 1.5 everywhere, and the inverse transform is
        // FFT times too loud.
        let scale = (FFT as f32).sqrt() / FFT as f32 / 1.5;
        let sounds: Vec<Buffer> = (0..STEMS * 2)
            .into_par_iter()
            .map(|channel| {
                let mut sound = Buffer::zeros(SEGMENT);
                let mut input = self.inverse.make_input_vec();
                let mut output = self.inverse.make_output_vec();
                for frame in 0..FRAMES {
                    for (band, v) in input.iter_mut().take(BANDS).enumerate() {
                        let at = band * a_band + frame * a_frame + channel * 2;
                        let (re, im) = (x[at] * gain + offset, x[at + 1] * gain + offset);
                        *v = Complex::new(re, im);
                    }
                    // Real signals have no imaginary part here, nor is there a top bin.
                    input[0].im = 0.0;
                    input[BANDS] = Complex::new(0.0, 0.0);
                    let _ = self.inverse.process(&mut input, &mut output);
                    let start = (frame * HOP) as isize - LEAD as isize;
                    for (i, (v, w)) in output.iter().zip(&self.window).enumerate() {
                        let n = start + i as isize;
                        if n >= 0 && n < SEGMENT as isize {
                            sound[n as usize] += v * w * scale;
                        }
                    }
                }
                sound
            })
            .collect();
        out.par_chunks_mut(STEMS * 2)
            .with_min_len(4096)
            .enumerate()
            .for_each(|(n, out)| {
                for (v, sound) in out.iter_mut().zip(&sounds) {
                    *v += sound[n];
                }
            });
    }
}

/// Take away the mean and divide by the standard deviation. Returns them.
fn standardise(x: &mut [f32]) -> (f32, f32) {
    let (sum, squares) = x
        .par_chunks(1 << 16)
        .map(crate::math::sums)
        .reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    let n = x.len() as f64;
    let mean = sum / n;
    let deviation = ((squares - n * mean * mean).max(0.0) / (n - 1.0)).sqrt();
    let (mean, deviation) = (mean as f32, deviation as f32);
    let scale = 1.0 / (1e-5 + deviation);
    x.par_chunks_mut(1 << 16)
        .for_each(|x| x.iter_mut().for_each(|v| *v = (*v - mean) * scale));
    (mean, deviation)
}
