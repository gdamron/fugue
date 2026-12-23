//! The two models under test, and measures of a spectrum's shape.

#[path = "../support/macro_voice.rs"]
mod macro_voice;

pub use macro_voice::*;

pub fn wavetable() -> usize {
    model_position("wavetable")
}

pub fn chords() -> usize {
    model_position("chords")
}

/// Power-weighted mean frequency (Hz) of bins between 20 Hz and 20 kHz.
pub fn centroid(p: &[f64], n: usize) -> f64 {
    let bin_hz = SRF / n as f64;
    let (mut num, mut den) = (0.0, 0.0);
    for (b, v) in p.iter().enumerate() {
        let f = b as f64 * bin_hz;
        if (20.0..=20_000.0).contains(&f) {
            num += f * v;
            den += v;
        }
    }
    num / den.max(1e-300)
}

/// Power in seven octave bands from 125 Hz to 16 kHz, in dB relative to the
/// power from 20 Hz up.
pub fn octave_bands_db(p: &[f64], n: usize) -> Vec<f64> {
    let bin_hz = SRF / n as f64;
    let total: f64 = p
        .iter()
        .enumerate()
        .filter(|(b, _)| *b as f64 * bin_hz >= 20.0)
        .map(|(_, v)| v)
        .sum();
    (0..7)
        .map(|i| {
            let (lo, hi) = (125.0 * 2f64.powi(i), 125.0 * 2f64.powi(i + 1));
            let band: f64 = p
                .iter()
                .enumerate()
                .filter(|(b, _)| (lo..hi).contains(&(*b as f64 * bin_hz)))
                .map(|(_, v)| v)
                .sum();
            power_db((band + 1e-18 * total) / total.max(1e-300))
        })
        .collect()
}

/// Mean absolute difference of two band vectors, in dB.
pub fn band_distance(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f64>() / a.len() as f64
}
