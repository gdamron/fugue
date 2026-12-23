//! The player's RMS formula, on top of the shared device rig.

#[path = "../support/device.rs"]
mod device_rig;

pub use device_rig::*;

/// The in-chat player's RMS of one channel (0 left, 1 right) of interleaved
/// device samples: sqrt(sum of squares / frames).
pub fn player_rms(device_samples: &[f32], channel: usize) -> f64 {
    let frames = device_samples.len() / 2;
    let sum: f64 = device_samples
        .iter()
        .skip(channel)
        .step_by(2)
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum();
    (sum / frames as f64).sqrt()
}

/// Largest absolute value of one channel of interleaved samples.
pub fn channel_peak(samples: &[f32], channel: usize) -> f32 {
    samples
        .iter()
        .skip(channel)
        .step_by(2)
        .fold(0.0f32, |m, x| m.max(x.abs()))
}

/// The difference between two levels in decibels.
pub fn db_apart(a: f64, b: f64) -> f64 {
    (20.0 * (a / b).log10()).abs()
}

/// Asserts a reported RMS is within 0.1 dB of the expected one.
pub fn assert_rms(reported: Option<f32>, expected: f64, what: &str) {
    let got = f64::from(reported.unwrap_or_else(|| panic!("{what}: no RMS reported")));
    assert!(
        db_apart(got, expected) <= 0.1,
        "{what}: reported {got}, device samples give {expected} ({} dB apart)",
        db_apart(got, expected)
    );
}
