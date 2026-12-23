//! Building the module on a named engine, trigger pulses, and the half-decay
//! point of a hit.

use super::*;

#[path = "../support/macro_voice.rs"]
mod macro_voice;

pub use macro_voice::hann_peak_near as peak_near;
pub use macro_voice::{
    assert_bounded, cents, fft, full_range, max_step, peak, seconds, voice, Input, Stress, Voice,
    SR, SRF,
};

/// The engines under test, in the order the spec appends them.
pub const NEW: [&str; 7] = [
    "string",
    "modal",
    "bass_drum",
    "snare_drum",
    "hi_hat",
    "filtered_noise",
    "particle_noise",
];

/// Length of a trigger pulse in frames (about 1.3 ms at 48 kHz).
pub const PULSE: usize = 64;
/// Frame at which the first trigger of a hit rises, so the module has run a
/// few blocks (with the trigger low) before it.
pub const T0: usize = 480;

/// A voice built with `{"model": name}` in its config, with the model's
/// position checked against the `model` control.
pub fn engine(name: &str) -> Voice {
    engine_with(name, json!({}))
}

/// As `engine`, with extra config keys merged in.
pub fn engine_with(name: &str, extra: Value) -> Voice {
    let mut config = extra;
    config["model"] = json!(name);
    let v = voice(config);
    let position = v
        .models
        .iter()
        .position(|m| m == name)
        .unwrap_or_else(|| panic!("model {name} is not among the options {:?}", v.models));
    let got = v.module.module().get_control("model");
    assert_eq!(
        got,
        Ok(position as f32),
        "config model {name} reads back as position {position}"
    );
    v
}

/// A trigger signal that is 1 for `PULSE` frames from each frame in `at`,
/// else 0.
pub fn pulses(at: &[usize]) -> impl Fn(usize) -> f32 {
    let at = at.to_vec();
    move |i| {
        if at.iter().any(|&t| i >= t && i < t + PULSE) {
            1.0
        } else {
            0.0
        }
    }
}

/// Peak of each `window`-frame window of `x`, advancing by `hop`.
pub fn windowed_peaks(x: &[f32], window: usize, hop: usize) -> Vec<f32> {
    (0..)
        .map(|k| k * hop)
        .take_while(|s| s + window <= x.len())
        .map(|s| peak(&x[s..s + window]))
        .collect()
}

/// -90 dBFS as a peak amplitude.
pub const MINUS_90_DB: f32 = 3.162_277_7e-5;

/// The frame, counted from the start of the render, at which a single hit
/// from silence has decayed to half of its peak: the first 50 ms window
/// (advancing 10 ms) after the loudest one whose peak is at or below half the
/// loudest window's peak. `None` when that does not happen within `x`.
pub fn half_decay_frame(x: &[f32]) -> Option<usize> {
    const HOP: usize = 480;
    let peaks = windowed_peaks(x, 2400, HOP);
    let (loudest, top) =
        peaks
            .iter()
            .enumerate()
            .fold((0, 0.0f32), |a, (i, p)| if *p > a.1 { (i, *p) } else { a });
    assert!(top > 1e-3, "the hit is silent (peak {top})");
    peaks
        .iter()
        .enumerate()
        .skip(loudest + 1)
        .find(|(_, p)| **p <= 0.5 * top)
        .map(|(k, _)| k * HOP)
}
