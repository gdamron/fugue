//! Test signals at 48 kHz, and what suites measure on a rendered one.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::f64::consts::TAU;

const RATE: f64 = 48_000.0;

pub fn sine(len: usize, freq: f64, amp: f32) -> Vec<f32> {
    let w = TAU * freq / RATE;
    (0..len)
        .map(|n| amp * (w * n as f64).sin() as f32)
        .collect()
}

/// White noise in [-amp, amp], the same for the same `seed` (not 0).
pub fn noise(len: usize, amp: f32, seed: u32) -> Vec<f32> {
    let mut s = seed;
    (0..len)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            ((s as f32 / u32::MAX as f32) * 2.0 - 1.0) * amp
        })
        .collect()
}

/// The largest of `values`, or 0. Panics on NaN, which `f32::max` drops.
fn largest(values: impl Iterator<Item = f32>) -> f32 {
    values.fold(0.0, |max, v| {
        assert!(!v.is_nan(), "a sample is not a number");
        max.max(v)
    })
}

pub fn peak(x: &[f32]) -> f32 {
    largest(x.iter().map(|v| v.abs()))
}

pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

/// A ratio of two amplitudes, in dB.
pub fn amplitude_db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

/// A ratio of two powers, in dB.
pub fn power_db(ratio: f64) -> f64 {
    10.0 * ratio.log10()
}

/// The largest step from one sample to the next: a click stands out in it.
pub fn max_step(x: &[f32]) -> f32 {
    largest(x.windows(2).map(|w| (w[1] - w[0]).abs()))
}

/// Panics at the first sample where `a` and `b` are not the same bits.
pub fn assert_identical(a: &[f32], b: &[f32], label: &str) {
    assert_eq!(a.len(), b.len(), "{label}: length mismatch");
    let differs = |(x, y): (&f32, &f32)| x.to_bits() != y.to_bits();
    if let Some(i) = a.iter().zip(b).position(differs) {
        panic!(
            "{label}: first difference at sample {i} ({} vs {})",
            a[i], b[i]
        );
    }
}

/// The largest difference between two signals at one sample.
pub fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "signals of one length");
    largest(a.iter().zip(b).map(|(x, y)| (x - y).abs()))
}

/// The samples where `x` rises past `level`; the first counts when it starts
/// above.
pub fn rises_past(x: &[f32], level: f32) -> Vec<usize> {
    (0..x.len())
        .filter(|&i| x[i] > level && (i == 0 || x[i - 1] <= level))
        .collect()
}

/// The samples where the gate `x` goes high.
pub fn rises(x: &[f32]) -> Vec<usize> {
    rises_past(x, 0.5)
}

/// The positions in `range` where `x` crosses zero upward, interpolated.
pub fn upward_crossings(x: &[f32], range: std::ops::Range<usize>) -> Vec<f64> {
    (range.start.max(1)..range.end.min(x.len()))
        .filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0)
        .map(|i| i as f64 - 1.0 + f64::from(-x[i - 1]) / f64::from(x[i] - x[i - 1]))
        .collect()
}

/// The samples' bits folded into one FNV-1a hash.
pub fn hash(x: &[f32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in x {
        for byte in v.to_bits().to_le_bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// How far `found` is from `wanted`, two frequencies, in cents.
pub fn cents(found: f64, wanted: f64) -> f64 {
    1200.0 * (found / wanted).log2()
}

/// In-place radix-2 FFT of `re + i im`, whose length is a power of two.
pub fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let twiddles: Vec<(f64, f64)> = (0..n / 2)
        .map(|k| (TAU * k as f64 / n as f64).sin_cos())
        .map(|(s, c)| (c, -s))
        .collect();
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = twiddles[k * step];
                let (a, b) = (start + k, start + k + len / 2);
                let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                (re[b], im[b]) = (re[a] - xr, im[a] - xi);
                (re[a], im[a]) = (re[a] + xr, im[a] + xi);
            }
        }
        len <<= 1;
    }
}
