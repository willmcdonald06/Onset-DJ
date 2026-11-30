// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! HTDemucs: two U-shaped networks, one over the waveform and one over its
//! spectrogram, that exchange what they know through a transformer at the bottom.
//! Each ends with all four stems, and the stems are the sum of the two.
//!
//! The architecture and weights are Meta's (Défossez et al., "Hybrid Transformers for
//! Music Source Separation", MIT licence); the code here is written from the published
//! model.

use rayon::prelude::*;

use crate::buffer::Buffer;
use crate::layers::{
    Attention, BandDecoder, BandEncoder, Keys, Project, TimeDecoder, TimeEncoder, TokenNorm,
};
use crate::signal::{BANDS, FRAMES, PARTS};
use crate::weights::Weights;
use crate::{Error, SEGMENT, STEMS};

/// Channels after each encoder layer.
pub const WIDTHS: [usize; 4] = [48, 96, 192, 384];
pub const DEPTH: usize = WIDTHS.len();
/// Size of the transformer's tokens.
pub const TOKEN: usize = 512;
pub const LAYERS: usize = 5;
/// Bands left at the transformer.
pub const BOTTOM_BANDS: usize = BANDS >> (2 * DEPTH);
/// Gain of the band embedding: the model's `emb_scale` (10) times `freq_emb` (0.2).
pub const EMBEDDING_GAIN: f32 = 2.0;

pub struct Network {
    band_encoders: Vec<BandEncoder>,
    time_encoders: Vec<TimeEncoder>,
    band_decoders: Vec<BandDecoder>,
    time_decoders: Vec<TimeDecoder>,
    embedding: Vec<f32>,
    band_in: Project,
    band_out: Project,
    time_in: Project,
    time_out: Project,
    band_norm: TokenNorm,
    time_norm: TokenNorm,
    band_layers: Vec<Attention>,
    time_layers: Vec<Attention>,
    band_positions: Vec<f32>,
    time_positions: Vec<f32>,
}

impl Network {
    pub fn new(w: &Weights) -> Result<Self, Error> {
        let width = |i: usize, first: usize| match i {
            0 => first,
            i => WIDTHS[i - 1],
        };
        let up = |i: usize| DEPTH - 1 - i;
        Ok(Self {
            band_encoders: (0..DEPTH)
                .map(|i| BandEncoder::read(w, i, width(i, PARTS), WIDTHS[i]))
                .collect::<Result<_, _>>()?,
            time_encoders: (0..DEPTH)
                .map(|i| TimeEncoder::read(w, i, width(i, 2), WIDTHS[i]))
                .collect::<Result<_, _>>()?,
            band_decoders: (0..DEPTH)
                .map(|i| {
                    let out = width(up(i), PARTS * STEMS);
                    BandDecoder::read(w, i, WIDTHS[up(i)], out, up(i) == 0)
                })
                .collect::<Result<_, _>>()?,
            time_decoders: (0..DEPTH)
                .map(|i| {
                    let out = width(up(i), 2 * STEMS);
                    TimeDecoder::read(w, i, WIDTHS[up(i)], out, up(i) == 0)
                })
                .collect::<Result<_, _>>()?,
            embedding: w.get("freq_emb.embedding.weight", &[BANDS / 4, WIDTHS[0]])?,
            band_in: Project::read(w, "channel_upsampler", WIDTHS[3], TOKEN)?,
            band_out: Project::read(w, "channel_downsampler", TOKEN, WIDTHS[3])?,
            time_in: Project::read(w, "channel_upsampler_t", WIDTHS[3], TOKEN)?,
            time_out: Project::read(w, "channel_downsampler_t", TOKEN, WIDTHS[3])?,
            band_norm: TokenNorm::read(w, "crosstransformer.norm_in", TOKEN)?,
            time_norm: TokenNorm::read(w, "crosstransformer.norm_in_t", TOKEN)?,
            band_layers: (0..LAYERS)
                .map(|i| {
                    let name = format!("crosstransformer.layers.{i}");
                    Attention::read(w, &name, TOKEN, i % 2 == 1)
                })
                .collect::<Result<_, _>>()?,
            time_layers: (0..LAYERS)
                .map(|i| {
                    let name = format!("crosstransformer.layers_t.{i}");
                    Attention::read(w, &name, TOKEN, i % 2 == 1)
                })
                .collect::<Result<_, _>>()?,
            band_positions: band_positions(),
            time_positions: time_positions(time_tokens()),
        })
    }

    /// From a segment's spectrogram and waveform to its stems', as [`Signal`](crate::signal::Signal) has them.
    /// Attention to the bands looks at one in `key_stride` frames. `go_on` is asked before every layer; it may block to pause, or return false to
    /// stop.
    pub fn run(
        &self,
        bands: Buffer,
        time: Buffer,
        key_stride: usize,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(Buffer, Buffer), Error> {
        let mut check = || match go_on() {
            true => Ok(()),
            false => Err(Error::Stopped),
        };
        let (mut x, mut xt) = (bands, time);

        let mut band_skips = Vec::with_capacity(DEPTH);
        let mut time_skips = Vec::with_capacity(DEPTH);
        let mut lengths = Vec::with_capacity(DEPTH);
        for i in 0..DEPTH {
            check()?;
            lengths.push(xt.len() / time_width(i));
            xt = self.time_encoders[i].run(&xt);
            time_skips.push(xt.clone());
            check()?;
            x = self.band_encoders[i].run(&x, FRAMES);
            if i == 0 {
                self.embed(&mut x);
            }
            band_skips.push(x.clone());
        }

        // Tokens, by time and then by band.
        check()?;
        let mut x = self.band_norm.run(&swap(&self.band_in.run(&x), FRAMES));
        add(&mut x, &self.band_positions);
        let mut xt = self.time_norm.run(&self.time_in.run(&xt));
        add(&mut xt, &self.time_positions);
        for (bands, time) in self.band_layers.iter().zip(&self.time_layers) {
            check()?;
            let keys = Keys {
                per_frame: BOTTOM_BANDS,
                stride: key_stride,
            };
            let y = match bands.is_cross() {
                true => bands.run(&x, Some(&xt), None),
                false => bands.run(&x, None, Some(keys)),
            };
            check()?;
            xt = match time.is_cross() {
                true => time.run(&xt, Some(&x), Some(keys)),
                false => time.run(&xt, None, None),
            };
            x = y;
        }
        check()?;
        let mut x = self.band_out.run(&swap(&x, BOTTOM_BANDS));
        let mut xt = self.time_out.run(&xt);

        for (bands, time) in self.band_decoders.iter().zip(&self.time_decoders) {
            let (Some(band_skip), Some(time_skip), Some(length)) =
                (band_skips.pop(), time_skips.pop(), lengths.pop())
            else {
                unreachable!("as many decoders as encoders");
            };
            check()?;
            x = bands.run(x, &band_skip, FRAMES);
            check()?;
            xt = time.run(xt, &time_skip, length);
        }

        Ok((x, xt))
    }

    fn embed(&self, x: &mut [f32]) {
        let width = WIDTHS[0];
        x.par_chunks_mut(FRAMES * width)
            .zip(self.embedding.par_chunks(width))
            .for_each(|(band, embedding)| {
                for row in band.chunks_exact_mut(width) {
                    for (v, e) in row.iter_mut().zip(embedding) {
                        *v += EMBEDDING_GAIN * e;
                    }
                }
            });
    }
}

/// Channels going into time encoder `i`.
pub fn time_width(i: usize) -> usize {
    match i {
        0 => 2,
        i => WIDTHS[i - 1],
    }
}

fn add(out: &mut [f32], x: &[f32]) {
    assert_eq!(out.len(), x.len());
    crate::math::add(out, x);
}

/// Swap the first two dimensions of `[a][b][token]`, given `b`.
fn swap(x: &[f32], b: usize) -> Buffer {
    let a = x.len() / (b * TOKEN);
    let mut out = Buffer::zeros(x.len());
    out.par_chunks_mut(a * TOKEN)
        .enumerate()
        .for_each(|(j, out)| {
            for (i, out) in out.chunks_exact_mut(TOKEN).enumerate() {
                let at = (i * b + j) * TOKEN;
                out.copy_from_slice(&x[at..at + TOKEN]);
            }
        });
    out
}

/// Sine embeddings of each token's time and band: `[time][band][token]`.
pub fn band_positions() -> Vec<f32> {
    let half = TOKEN / 2;
    let mut out = Vec::with_capacity(FRAMES * BOTTOM_BANDS * TOKEN);
    for time in 0..FRAMES {
        for band in 0..BOTTOM_BANDS {
            for position in [time, band] {
                for i in (0..half).step_by(2) {
                    let rate = (-(i as f64) * 10_000f64.ln() / half as f64).exp();
                    let phase = position as f64 * rate;
                    out.extend([phase.sin() as f32, phase.cos() as f32]);
                }
            }
        }
    }
    out
}

/// Sine embeddings of each step: `[time][token]`.
pub fn time_positions(steps: usize) -> Vec<f32> {
    let half = TOKEN / 2;
    let phase =
        |step: usize, i: usize| step as f64 / 10_000f64.powf(i as f64 / (half as f64 - 1.0));
    let mut out = Vec::with_capacity(steps * TOKEN);
    for step in 0..steps {
        out.extend((0..half).map(|i| phase(step, i).cos() as f32));
        out.extend((0..half).map(|i| phase(step, i).sin() as f32));
    }
    out
}

/// Steps of the time branch at the transformer.
pub fn time_tokens() -> usize {
    (0..DEPTH).fold(SEGMENT, |n, _| n.div_ceil(4))
}
