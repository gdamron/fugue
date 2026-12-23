//! Acceptance tests for the `filter` module's EQ modes (bell, shelves,
//! notch), its `boost` / `q` / `bypass` / `slope` controls, and the
//! guarantee that `lowpass` / `highpass` / `bandpass` render as before.
//! Written from the spec and the pinned public interface alone; they drive
//! only the public registry and `Module` API at 48 kHz.
//!
//! Magnitude references are the RBJ Audio EQ Cookbook digital responses
//! (`rbj.rs`). Gains are measured as the RMS ratio of a steady sine tone
//! (RMS·√2 amplitude, never sampled peaks), after half a second of settling.
//!
//! Run with `cargo test --release --test filter_eq_acceptance`.

mod bypass;
#[path = "../support/filter_rig.rs"]
mod filter_rig;
mod legacy;
mod motion;
mod rbj;
mod response;
#[path = "../support/signal.rs"]
mod signal;

use serde_json::Value;

pub use filter_rig::*;
pub use signal::{hash, max_diff, max_step, noise, rms, sine};

pub const SR: u32 = 48_000;
/// Samples in one millisecond.
pub const MS: usize = SR as usize / 1000;
/// Peak amplitude of every test tone and noise signal. Chosen so a +12 dB
/// boost peaks at 1.0, leaving headroom below the ±4 bound.
pub const AMP: f32 = 0.25;

pub fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

/// Measured steady-state gain in dB of a filter built from `config` for a
/// sine at `freq`: half a second settles (many time constants even for
/// q = 8 at 100 Hz), the next second is measured as an output/input RMS
/// ratio over the same samples.
pub fn tone_gain_db(config: &Value, freq: f64) -> f64 {
    let (skip, len) = (SR as usize / 2, SR as usize);
    let input = sine(skip + len, freq, AMP);
    let out = filter(config.clone()).run(&input, &[]);
    db(rms(&out[skip..]) / rms(&input[skip..]))
}
