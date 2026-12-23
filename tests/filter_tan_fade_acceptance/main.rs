//! Acceptance tests for the `filter` module's cutoff accuracy at high
//! frequencies and its crossfade when `filter_type` changes while audio
//! plays. Written from the spec and the public `Module` API alone.
//!
//! - `cutoff.rs`: lowpass / highpass / bandpass place the cutoff within
//!   0.1% of the set frequency from 20 Hz up to 0.45 × the sample rate, at
//!   44.1, 48 and 96 kHz, measured from the rendered response.
//! - `fade.rs`: a live `filter_type` change crossfades over about 10 ms
//!   without a step larger than either response's own.
//! - `steady.rs`: with no type switch, every type is unchanged at low
//!   cutoffs (within -90 dBFS of references computed here).
//!
//! Gains are fitted amplitudes of a steady sine (least squares on the sine
//! and cosine at the tone's frequency over many cycles), never sampled peaks.
//!
//! Run with `cargo test --release --test filter_tan_fade_acceptance`.

mod cutoff;
mod fade;
mod reference;
mod steady;

#[path = "../support/filter_rig.rs"]
mod filter_rig;
#[path = "../support/signal.rs"]
mod signal;

use serde_json::Value;
use std::f64::consts::TAU;

pub use filter_rig::filter_at as filter;
pub use filter_rig::*;
pub use signal::{max_diff, max_step, noise, peak};

/// The sample rates the cutoff contract covers.
pub const RATES: [u32; 3] = [44_100, 48_000, 96_000];
/// -90 dBFS as a linear sample difference.
pub const MINUS_90_DBFS: f32 = 3.162_277_7e-5;

/// The `filter_type` options in their control order.
pub const TYPES: [&str; 7] = [
    "lowpass",
    "highpass",
    "bandpass",
    "bell",
    "lowshelf",
    "highshelf",
    "notch",
];

/// The position of `name` among the `filter_type` options, as `set_control`
/// takes it.
pub fn type_position(name: &str) -> f32 {
    TYPES
        .iter()
        .position(|t| *t == name)
        .expect("a filter type") as f32
}

/// Renders `input` through a fresh filter built from `config`.
pub fn render(sr: u32, config: &Value, input: &[f32]) -> Vec<f32> {
    filter(sr, config).run(input, &[])
}

pub fn sine(sr: u32, len: usize, freq: f64, amp: f32) -> Vec<f32> {
    let w = TAU * freq / f64::from(sr);
    (0..len)
        .map(|n| amp * (w * n as f64).sin() as f32)
        .collect()
}

/// A band-limited sawtooth summed from its harmonics below `top` Hz, so its
/// reset is a smooth ramp rather than a one-sample jump.
pub fn saw(sr: u32, len: usize, f0: f64, top: f64, amp: f32) -> Vec<f32> {
    let harmonics = (top / f0) as usize;
    let w = TAU * f0 / f64::from(sr);
    let scale = f64::from(amp) * 2.0 / std::f64::consts::PI;
    (0..len)
        .map(|n| {
            let p = w * n as f64;
            let sum: f64 = (1..=harmonics)
                .map(|k| (k as f64 * p).sin() / k as f64)
                .sum();
            (scale * sum) as f32
        })
        .collect()
}

/// Least-squares fit of `x` (starting at sample `start` of the render) to
/// a·sin + b·cos at `freq`. Exact for a pure sinusoid over any window.
pub fn fit(sr: u32, x: &[f32], start: usize, freq: f64) -> (f64, f64) {
    let w = TAU * freq / f64::from(sr);
    let (mut ss, mut cc, mut sc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let p = w * (start + i) as f64;
        let (s, c) = p.sin_cos();
        let v = f64::from(v);
        ss += s * s;
        cc += c * c;
        sc += s * c;
        xs += v * s;
        xc += v * c;
    }
    let det = ss * cc - sc * sc;
    ((xs * cc - xc * sc) / det, (xc * ss - xs * sc) / det)
}
