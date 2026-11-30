// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Matrix products and elementwise functions. The elementwise ones are plain loops
//! that the compiler vectorises, built twice on x86-64: once for any CPU, once for
//! AVX2, picked at run time.

use std::f32::consts::FRAC_1_SQRT_2;

/// A matrix laid out in a slice: `rows` apart by row, `columns` apart by column.
#[derive(Clone, Copy)]
pub struct Matrix<'a> {
    pub data: &'a [f32],
    pub rows: usize,
    pub columns: usize,
}

/// `out += a · b`, with `a` m×k, `b` k×n and `out` m×n, its rows `stride` apart.
#[allow(clippy::too_many_arguments)]
pub fn multiply(
    m: usize,
    k: usize,
    n: usize,
    a: Matrix,
    b: Matrix,
    out: &mut [f32],
    stride: usize,
) {
    if m == 0 || k == 0 || n == 0 {
        return;
    }
    let last = |m: &Matrix, r: usize, c: usize| (r - 1) * m.rows + (c - 1) * m.columns;
    assert!(last(&a, m, k) < a.data.len(), "a is too small");
    assert!(last(&b, k, n) < b.data.len(), "b is too small");
    assert!(stride >= n && (m - 1) * stride + n <= out.len(), "out");
    // SAFETY: the asserts keep every element reached inside its slice; `out` is a
    // unique borrow whose rows don't overlap (stride >= n).
    unsafe {
        matrixmultiply::sgemm(
            m,
            k,
            n,
            1.0,
            a.data.as_ptr(),
            a.rows as isize,
            a.columns as isize,
            b.data.as_ptr(),
            b.rows as isize,
            b.columns as isize,
            1.0,
            out.as_mut_ptr(),
            stride as isize,
            1,
        );
    }
}

/// Defines a function that runs `$body` compiled for AVX2 where the CPU has it.
macro_rules! vectorised {
    ($(#[$doc:meta])* pub fn $name:ident($($arg:ident: $type:ty),*) $(-> $ret:ty)? $body:block) => {
        $(#[$doc])*
        pub fn $name($($arg: $type),*) $(-> $ret)? {
            #[inline(always)]
            fn run($($arg: $type),*) $(-> $ret)? $body
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2,fma")]
                fn avx2($($arg: $type),*) $(-> $ret)? {
                    run($($arg),*)
                }
                if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                    // SAFETY: the CPU has the features.
                    return unsafe { avx2($($arg),*) };
                }
            }
            run($($arg),*)
        }
    };
}

/// e^x, within about 1e-7 relative, for x up to 60 either way. Past that it stays put:
/// what comes of it only ever rounds away, and smaller results would turn the products
/// that follow into denormal numbers, which are many times slower.
#[inline(always)]
fn exp(x: f32) -> f32 {
    let x = x.clamp(-60.0, 60.0);
    // Adding and taking away 1.5 · 2^23 rounds to a whole number, and leaves the
    // number in the low bits on the way.
    const ROUND: f32 = 12_582_912.0;
    let shifted = x * std::f32::consts::LOG2_E + ROUND;
    let n = shifted - ROUND;
    let r = x - n * 0.693_359_4 - n * -2.121_944_4e-4;
    let p = 1.0
        + r * (1.0
            + r * (0.5
                + r * (0.166_666_67
                    + r * (0.041_666_67 + r * (0.008_333_333 + r * 0.001_388_889)))));
    let power = shifted.to_bits().wrapping_add(127).wrapping_shl(23);
    p * f32::from_bits(power)
}

vectorised! {
    /// The exact (erf) GELU, in place. Abramowitz & Stegun 7.1.26, within 1.5e-7.
    pub fn gelu(x: &mut [f32]) {
        for v in x {
            let z = v.abs() * FRAC_1_SQRT_2;
            let t = 1.0 / (1.0 + 0.327_591_1 * z);
            let p = t * (0.254_829_6
                + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
            let erfc = p * exp(-z * z);
            // x · Φ(x): half the complement on the negative side.
            let tail = 0.5 * *v * erfc;
            let positive = *v - tail;
            *v = if *v >= 0.0 {
                positive
            } else {
                tail
            };
        }
    }
}

vectorised! {
    /// GLU over one row: `out += scale · a · σ(b)` where `row` is `a` then `b`.
    pub fn glu_add(row: &[f32], scale: &[f32], out: &mut [f32]) {
        let (a, b) = row.split_at(row.len() / 2);
        for (((out, a), b), s) in out.iter_mut().zip(a).zip(b).zip(scale) {
            *out += s * a / (1.0 + exp(-b));
        }
    }
}

vectorised! {
    /// Softmax in place.
    pub fn softmax(x: &mut [f32]) {
        let max = x.iter().fold(f32::MIN, |m, v| m.max(*v));
        for v in x.iter_mut() {
            *v = exp(*v - max);
        }
        let scale = 1.0 / sum(x);
        for v in x {
            *v *= scale;
        }
    }
}

/// Sums in lanes, so that it vectorises.
#[inline(always)]
fn sum(x: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 16];
    let (chunks, rest) = x.as_chunks::<16>();
    for chunk in chunks {
        for (lane, v) in lanes.iter_mut().zip(chunk) {
            *lane += v;
        }
    }
    lanes.iter().sum::<f32>() + rest.iter().sum::<f32>()
}

vectorised! {
    /// The sum of `x` and of its squares, precise enough for means of millions.
    pub fn sums(x: &[f32]) -> (f64, f64) {
        let (mut total, mut squares) = (0.0f64, 0.0f64);
        for block in x.chunks(4096) {
            let mut s = [0.0f32; 16];
            let mut q = [0.0f32; 16];
            let (chunks, rest) = block.as_chunks::<16>();
            for chunk in chunks {
                for ((s, q), v) in s.iter_mut().zip(&mut q).zip(chunk) {
                    *s += v;
                    *q += v * v;
                }
            }
            for v in rest {
                s[0] += v;
                q[0] += v * v;
            }
            total += f64::from(s.iter().sum::<f32>());
            squares += f64::from(q.iter().sum::<f32>());
        }
        (total, squares)
    }
}

vectorised! {
    /// `row = (row − mean) · scale · weight + bias`.
    pub fn normalise(row: &mut [f32], mean: f32, scale: f32, weight: &[f32], bias: &[f32]) {
        for ((v, w), b) in row.iter_mut().zip(weight).zip(bias) {
            *v = (*v - mean) * scale * w + b;
        }
    }
}

vectorised! {
    /// `out += scale · x`.
    pub fn add_scaled(out: &mut [f32], x: &[f32], scale: &[f32]) {
        for ((o, v), s) in out.iter_mut().zip(x).zip(scale) {
            *o += v * s;
        }
    }
}

vectorised! {
    /// `out += x`.
    pub fn add(out: &mut [f32], x: &[f32]) {
        for (o, v) in out.iter_mut().zip(x) {
            *o += v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_is_close() {
        for i in -6000..6000 {
            let x = i as f32 * 0.01;
            let expected = f64::from(x).exp();
            assert!((f64::from(exp(x)) / expected - 1.0).abs() < 5e-7, "{x}");
        }
        assert!(exp(-1000.0) < 1e-25);
    }

    #[test]
    fn gelu_matches_known_values() {
        // From PyTorch.
        let mut x = [-3.0, -1.0, -0.5, 0.0, 0.5, 1.0, 3.0];
        gelu(&mut x);
        let expected = [
            -0.004_049_69,
            -0.158_655_26,
            -0.154_268_77,
            0.0,
            0.345_731_23,
            0.841_344_7,
            2.995_950_3,
        ];
        for (a, b) in x.iter().zip(expected) {
            assert!((a - b).abs() < 1e-6, "{a} {b}");
        }
    }

    #[test]
    fn softmax_sums_to_one() {
        let mut x: Vec<f32> = (0..100).map(|i| (i as f32 * 0.37).sin() * 5.0).collect();
        softmax(&mut x);
        assert!((x.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        let mut huge = [1e30, 0.0];
        softmax(&mut huge);
        assert_eq!(huge[0], 1.0);
    }

    #[test]
    fn multiplies() {
        // [1 2; 3 4] · [5 6; 7 8], added to ones.
        let mut out = [1.0; 4];
        let a = Matrix {
            data: &[1.0, 2.0, 3.0, 4.0],
            rows: 2,
            columns: 1,
        };
        let b = Matrix {
            data: &[5.0, 6.0, 7.0, 8.0],
            rows: 2,
            columns: 1,
        };
        multiply(2, 2, 2, a, b, &mut out, 2);
        assert_eq!(out, [20.0, 23.0, 44.0, 51.0]);
    }
}
