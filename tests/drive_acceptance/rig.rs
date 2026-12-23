//! Shared rig: building the module, rendering blocks, and measurement helpers.

use super::*;
use std::f64::consts::PI;

#[path = "../support/signal.rs"]
mod signal;
#[path = "../support/unit.rs"]
mod unit;

pub use signal::{max_step, rms};
pub use unit::{sine, Unit, SR};

pub const SRF: f64 = SR as f64;
pub const SHAPES: [&str; 6] = ["soft", "hard", "fold", "asymmetric", "bits", "rate"];
/// Shapes that keep level (everything but sample-rate reduction).
pub const LEVEL_KEEPING: [&str; 5] = ["soft", "hard", "fold", "asymmetric", "bits"];

pub fn drive(config: Value) -> Unit {
    drive_at(SR, config)
}

pub fn drive_at(sample_rate: u32, config: Value) -> Unit {
    let mut unit = unit::try_build_at("drive", sample_rate, config.clone())
        .unwrap_or_else(|err| panic!("drive builds with {config}: {err}"));
    unit.block = 256;
    unit
}

impl Unit {
    /// Renders `frames` frames of `sig(absolute index)`.
    pub fn play(&mut self, frames: usize, sig: &dyn Fn(usize) -> f32) -> Vec<f32> {
        self.play_with(frames, sig, &mut |_, _| {})
    }

    /// As [`Self::play`], `hook(index, unit)` running before each block.
    pub fn play_with(
        &mut self,
        frames: usize,
        sig: &dyn Fn(usize) -> f32,
        hook: &mut dyn FnMut(usize, &mut Unit),
    ) -> Vec<f32> {
        self.run_with(frames, &[("audio", sig)], hook)
            .swap_remove(0)
    }
}

pub fn sine_at(amp: f64, freq: f64, sample_rate: f64) -> impl Fn(usize) -> f32 {
    move |i| (amp * (2.0 * PI * freq * i as f64 / sample_rate).sin()) as f32
}

pub fn secs(s: f64) -> usize {
    (s * SRF) as usize
}

pub fn mean(x: &[f32]) -> f64 {
    x.iter().map(|v| f64::from(*v)).sum::<f64>() / x.len() as f64
}

/// Amplitude of the `freq` component over `x` (use whole periods).
pub fn tone_amp(x: &[f32], freq: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let ph = 2.0 * PI * freq * i as f64 / SRF;
        re += f64::from(*v) * ph.cos();
        im += f64::from(*v) * ph.sin();
    }
    2.0 * re.hypot(im) / x.len() as f64
}

/// Power spectrum (bins 0..=n/2) of `x` under a 4-term Blackman-Harris window.
pub fn power_spectrum(x: &[f32]) -> Vec<f64> {
    let n = x.len();
    assert!(n.is_power_of_two());
    let w = |i: usize| {
        let p = 2.0 * PI * i as f64 / n as f64;
        0.35875 - 0.48829 * p.cos() + 0.14128 * (2.0 * p).cos() - 0.01168 * (3.0 * p).cos()
    };
    let mut re: Vec<f64> = (0..n).map(|i| f64::from(x[i]) * w(i)).collect();
    let mut im = vec![0.0; n];
    signal::fft(&mut re, &mut im);
    (0..=n / 2).map(|k| re[k] * re[k] + im[k] * im[k]).collect()
}

/// Deterministic white noise in [-1, 1).
pub fn noise(seed: u32) -> impl FnMut() -> f32 {
    let mut s = seed;
    move || {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (s >> 8) as f32 / (1 << 23) as f32 - 1.0
    }
}
