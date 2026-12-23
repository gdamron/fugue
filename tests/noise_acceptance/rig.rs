//! Shared rig: building the module, rendering blocks, and spectrum helpers.

use super::*;

#[path = "../support/signal.rs"]
mod signal;
#[path = "../support/unit.rs"]
mod unit;

use signal::fft;
pub use signal::{peak, rms};
pub use unit::{Unit, SR};

pub const SRF: f64 = SR as f64;

pub fn noise(config: Value) -> Unit {
    let mut unit = unit::build("noise", config);
    unit.block = 256;
    unit
}

/// Noise seeded with `seed`.
pub fn seeded(seed: u64) -> Unit {
    noise(json!({ "seed": seed }))
}

impl Unit {
    /// Renders `frames` frames; returns (white, pink).
    pub fn render(&mut self, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (white, pink) = (self.output("white"), self.output("pink"));
        let mut out = self.run(frames, &[]);
        (
            std::mem::take(&mut out[white]),
            std::mem::take(&mut out[pink]),
        )
    }

    /// As [`Self::render`], in `block`-sized calls.
    pub fn render_blocks(&mut self, frames: usize, block: usize) -> (Vec<f32>, Vec<f32>) {
        self.block = block;
        self.render(frames)
    }
}

pub fn seconds(s: f64) -> usize {
    (s * SRF) as usize
}

pub fn mean(x: &[f32]) -> f64 {
    x.iter().map(|v| f64::from(*v)).sum::<f64>() / x.len() as f64
}

pub const SEGMENT: usize = 32768;

/// Welch-averaged one-sided power spectrum: Hann window, 50% overlap,
/// `SEGMENT`-point segments. Bin `k` sits at `k * SR / SEGMENT` Hz.
pub fn welch_psd(x: &[f32]) -> Vec<f64> {
    let window: Vec<f64> = (0..SEGMENT)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / SEGMENT as f64).cos())
        .collect();
    let mut psd = vec![0.0; SEGMENT / 2 + 1];
    let mut segments = 0;
    let mut start = 0;
    while start + SEGMENT <= x.len() {
        let mut re: Vec<f64> = (0..SEGMENT)
            .map(|i| f64::from(x[start + i]) * window[i])
            .collect();
        let mut im = vec![0.0; SEGMENT];
        fft(&mut re, &mut im);
        for k in 0..=SEGMENT / 2 {
            psd[k] += re[k] * re[k] + im[k] * im[k];
        }
        segments += 1;
        start += SEGMENT / 2;
    }
    assert!(segments > 8, "enough segments to average");
    psd.iter().map(|p| p / f64::from(segments)).collect()
}

/// Mean power (in dB) per third-octave band from 50 Hz to 10 kHz, as
/// (log2 of the band's geometric centre in Hz, dB). Mean power per bin, not
/// summed power, so the result is a spectral density: white is flat, pink
/// falls 3 dB per octave.
pub fn third_octave_density_db(psd: &[f64]) -> Vec<(f64, f64)> {
    let hz_per_bin = SRF / SEGMENT as f64;
    let mut bands = Vec::new();
    for k in 0..22 {
        let lo = 50.0 * 2f64.powf(f64::from(k) / 3.0);
        let hi = (50.0 * 2f64.powf(f64::from(k + 1) / 3.0)).min(10_000.0);
        let bins: Vec<f64> = (1..psd.len())
            .filter(|b| {
                let f = *b as f64 * hz_per_bin;
                f >= lo && f < hi
            })
            .map(|b| psd[b])
            .collect();
        assert!(bins.len() >= 4, "band {lo}-{hi} Hz has bins to average");
        let power = bins.iter().sum::<f64>() / bins.len() as f64;
        bands.push(((lo * hi).sqrt().log2(), 10.0 * power.log10()));
    }
    bands
}

/// Least-squares slope in dB per octave of `(log2 f, dB)` points.
pub fn slope_db_per_octave(points: &[(f64, f64)]) -> f64 {
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let num: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let den: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    num / den
}
