// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! A small FLAC encoder for stems files: 16-bit, up to eight independent channels,
//! fixed predictors and Rice codes. Files come out a little larger than from the
//! reference encoder's linear prediction, and any decoder plays them.
//!
//! Blocks say where in the track they are (a "variable block size" stream), so parts of a
//! file can be encoded in any order and put together afterwards.
//!
//! Not RT-safe.

const BLOCK: usize = 4096;
/// Rice partitions per block: 2 to this power.
const PARTITION_ORDER: u32 = 4;
const PARTITIONS: usize = 1 << PARTITION_ORDER;
const MAX_FIXED_ORDER: usize = 4;
/// The largest Rice parameter that isn't the escape code.
const MAX_RICE: u32 = 14;

/// What a file starts with, `frames` long in all, with one comment tag.
pub fn header(sample_rate: u32, channels: usize, frames: u64, comment: &str) -> Vec<u8> {
    let mut bits = Bits::default();
    for byte in b"fLaC" {
        bits.put((*byte).into(), 8);
    }
    // STREAMINFO.
    bits.put(0, 8);
    bits.put(34, 24);
    // The smallest (allowed) and largest block.
    bits.put(16, 16);
    bits.put(BLOCK as u64, 16);
    // Smallest and largest frame: unknown.
    bits.put(0, 24);
    bits.put(0, 24);
    bits.put(sample_rate.into(), 20);
    bits.put(channels as u64 - 1, 3);
    bits.put(15, 5);
    bits.put(frames, 36);
    let mut out = bits.bytes;
    // The audio's MD5: unknown.
    out.extend([0; 16]);
    let vendor = "Onset DJ";
    let tag = format!("COMMENT={comment}");
    let length = 4 + vendor.len() + 4 + 4 + tag.len();
    // The last metadata block, of type 4 (Vorbis comment).
    out.push(0x84);
    out.extend(&(length as u32).to_be_bytes()[1..]);
    out.extend((vendor.len() as u32).to_le_bytes());
    out.extend(vendor.as_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend((tag.len() as u32).to_le_bytes());
    out.extend(tag.as_bytes());
    out
}

/// Encode interleaved samples that start at frame `first` of the file. Those beyond full
/// scale are clipped.
pub fn encode(interleaved: &[f32], channels: usize, first: u64) -> Vec<u8> {
    assert!((1..=8).contains(&channels));
    let mut out = Vec::new();
    for (i, samples) in interleaved.chunks(BLOCK * channels).enumerate() {
        block(samples, channels, first + (i * BLOCK) as u64, &mut out);
    }
    out
}

fn block(interleaved: &[f32], channels: usize, first: u64, out: &mut Vec<u8>) {
    let length = interleaved.len() / channels;
    if length == 0 {
        return;
    }
    let mut bits = Bits::default();
    // Sync code, variable block size.
    bits.put(0xfff9, 16);
    // The block's length follows the header (16 bits); the rate is in the header at the
    // start of the file.
    bits.put(0b0111, 4);
    bits.put(0b0000, 4);
    bits.put(channels as u64 - 1, 4);
    // 16 bits per sample, and a reserved bit.
    bits.put(0b1000, 4);
    bits.put_utf8(first);
    bits.put(length as u64 - 1, 16);
    let crc = crc8(&bits.bytes);
    bits.put(crc.into(), 8);
    for channel in 0..channels {
        let samples: Vec<i32> = interleaved
            .iter()
            .skip(channel)
            .step_by(channels)
            .map(|v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i32)
            .collect();
        subframe(&samples, &mut bits);
    }
    bits.align();
    let crc = crc16(&bits.bytes);
    bits.put(crc.into(), 16);
    out.extend(bits.bytes);
}

fn subframe(samples: &[i32], bits: &mut Bits) {
    if samples.iter().all(|s| *s == samples[0]) {
        bits.put(0b0000_0000, 8);
        bits.put_signed(samples[0], 16);
        return;
    }
    let (order, residual) = best_predictor(samples);
    let order_bits = order as u64;
    bits.put((0b001_000 | order_bits) << 1, 8);
    for s in &samples[..order] {
        bits.put_signed(*s, 16);
    }
    // Rice codes with 4-bit parameters. Short blocks (the last) aren't split.
    let split = samples.len() == BLOCK;
    let (partition_order, parts) = match split {
        true => (PARTITION_ORDER, PARTITIONS),
        false => (0, 1),
    };
    bits.put(0, 2);
    bits.put(partition_order.into(), 4);
    let size = samples.len() / parts;
    let mut rest = residual.as_slice();
    for part in 0..parts {
        let count = match part {
            // The warm-up samples are taken off the first partition.
            0 => size - order,
            _ => size,
        };
        let (now, later) = rest.split_at(count);
        rest = later;
        rice(now, bits);
    }
}

/// The fixed predictor with the smallest residual, and the residual.
fn best_predictor(samples: &[i32]) -> (usize, Vec<i32>) {
    let cost = |x: &[i32]| x.iter().map(|v| u64::from(v.unsigned_abs())).sum::<u64>();
    let mut best = (0, samples.to_vec());
    let mut best_cost = cost(samples);
    let mut current = samples.to_vec();
    for order in 1..=MAX_FIXED_ORDER.min(samples.len() - 1) {
        // Each order is the difference of the one before.
        current = current.windows(2).map(|w| w[1] - w[0]).collect();
        let cost = cost(&current);
        if cost < best_cost {
            best_cost = cost;
            best = (order, current.clone());
        }
    }
    best
}

fn rice(residual: &[i32], bits: &mut Bits) {
    let folded = |v: i32| ((v << 1) ^ (v >> 31)) as u32;
    let sum: u64 = residual.iter().map(|v| u64::from(folded(*v))).sum();
    let size = |k: u32| -> u64 {
        residual
            .iter()
            .map(|v| u64::from(folded(*v) >> k) + 1 + u64::from(k))
            .sum()
    };
    let mean = sum / (residual.len() as u64).max(1);
    let guess = mean.checked_ilog2().unwrap_or(0).min(MAX_RICE);
    let around = guess.saturating_sub(1)..=(guess + 1).min(MAX_RICE);
    let k = around.min_by_key(|k| size(*k)).unwrap_or(guess);
    bits.put(k.into(), 4);
    for v in residual {
        let v = folded(*v);
        bits.put_zeros(v >> k);
        // The one that ends the zeros, and the low bits.
        bits.put(1 << k | u64::from(v) & ((1 << k) - 1), k + 1);
    }
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits {
    /// The lowest `n` bits of `value`, most significant first. At most 36.
    fn put(&mut self, value: u64, n: u32) {
        let value = value & ((1 << n) - 1);
        self.held = self.held << n | value;
        self.count += n;
        while self.count >= 8 {
            self.count -= 8;
            self.bytes.push((self.held >> self.count) as u8);
        }
        self.held &= (1 << self.count) - 1;
    }

    fn put_signed(&mut self, value: i32, n: u32) {
        self.put(value as u32 as u64, n);
    }

    fn put_zeros(&mut self, mut n: u32) {
        while n > 32 {
            self.put(0, 32);
            n -= 32;
        }
        self.put(0, n);
    }

    /// A number the way UTF-8 writes a character (and beyond its range).
    fn put_utf8(&mut self, value: u64) {
        if value < 0x80 {
            self.put(value, 8);
            return;
        }
        // Bytes after the first, six bits each; the first has 6 − that many.
        let mut more = 1;
        while value >> (6 * more + 6 - more) != 0 {
            more += 1;
        }
        let lead = !0u64 << (7 - more);
        self.put(lead | value >> (6 * more), 8);
        for i in (0..more).rev() {
            self.put(0x80 | value >> (6 * i) & 0x3f, 8);
        }
    }

    fn align(&mut self) {
        let missing = (8 - self.count % 8) % 8;
        self.put(0, missing);
    }
}

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc: u8, _| match crc & 0x80 {
            0 => crc << 1,
            _ => crc << 1 ^ 0x07,
        })
    })
}

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, byte| {
        let crc = crc ^ u16::from(*byte) << 8;
        (0..8).fold(crc, |crc: u16, _| match crc & 0x8000 {
            0 => crc << 1,
            _ => crc << 1 ^ 0x8005,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Source;

    /// Write, read back with symphonia (which checks the CRCs), and compare.
    fn roundtrip(name: &str, channels: usize, samples: &[i16]) {
        let dir = std::env::temp_dir().join(format!("onset-flac-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.flac");
        let floats: Vec<f32> = samples.iter().map(|s| f32::from(*s) / 32768.0).collect();
        // In uneven pieces, encoded last to first.
        const PIECE: usize = 9000;
        let frames = (samples.len() / channels) as u64;
        let mut file = header(44_100, channels, frames, "hello=1");
        let mut pieces: Vec<Vec<u8>> = floats
            .chunks(channels * PIECE)
            .enumerate()
            .rev()
            .map(|(i, piece)| encode(piece, channels, (i * PIECE) as u64))
            .collect();
        pieces.reverse();
        file.extend(pieces.concat());
        std::fs::write(&path, file).unwrap();

        let mut source = Source::open(&path).unwrap();
        assert_eq!(source.comment.as_deref(), Some("hello=1"));
        assert_eq!((source.sample_rate, source.channels), (44_100, channels));
        assert_eq!(source.frames, Some((samples.len() / channels) as u64));
        let mut read = Vec::new();
        while let Some(planar) = source.next_planar().unwrap() {
            for i in 0..planar[0].len() {
                read.extend(planar.iter().map(|c| (c[i] * 32768.0).round() as i16));
            }
        }
        assert!(read == samples, "{name}: {} {}", read.len(), samples.len());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn noise(n: usize, amplitude: f32) -> Vec<i16> {
        let mut seed = 1u32;
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed as i32 as f32 / i32::MAX as f32) * amplitude) as i16
            })
            .collect()
    }

    #[test]
    fn lossless() {
        let music: Vec<i16> = (0..8 * 10_001)
            .map(|i| {
                let (t, c) = ((i / 8) as f32, (i % 8) as f32);
                ((t * 0.01 * (c + 1.0)).sin() * 4000.0 * c) as i16
            })
            .collect();
        roundtrip("music", 8, &music);
        roundtrip("noise", 2, &noise(50_000, 32767.0));
        roundtrip("quiet", 2, &noise(50_000, 2.0));
        roundtrip("silence", 8, &vec![0; 8 * 5000]);
        roundtrip("one frame", 2, &[5, -5]);
        roundtrip("one over", 1, &noise(4097, 1000.0));
        // Jumps between the extremes: the largest residuals there can be.
        let square: Vec<i16> = (0..20_000)
            .map(|i| match (i / 7) % 2 {
                0 => i16::MIN,
                _ => i16::MAX,
            })
            .collect();
        roundtrip("square", 1, &square);
    }

    #[test]
    fn long_files() {
        // To where the position takes four bytes.
        let mut samples = vec![0i16; 4096 * 2100];
        for (i, s) in samples.iter_mut().enumerate() {
            *s = (i / 4096) as i16;
        }
        roundtrip("long", 1, &samples);
    }

    #[test]
    fn clips() {
        let dir = std::env::temp_dir().join(format!("onset-flac-{}-clip", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.flac");
        let mut file = header(44_100, 1, 3, "");
        file.extend(encode(&[2.0, -2.0, f32::NAN], 1, 0));
        std::fs::write(&path, file).unwrap();
        let mut source = Source::open(&path).unwrap();
        let read = source.next_planar().unwrap().unwrap()[0].clone();
        assert_eq!(read, [32767.0 / 32768.0, -1.0, 0.0]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
