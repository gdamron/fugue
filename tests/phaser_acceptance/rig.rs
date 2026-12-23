//! Shared rig: the phaser built through the public registry and driven block
//! by block, plus test signals and metrics.

use super::*;

#[path = "../support/signal.rs"]
mod signal;
#[path = "../support/unit.rs"]
mod unit;

pub use signal::{max_step, noise, peak, rms, sine};
pub use unit::{secs, Unit, SR};

pub fn build(config: Value) -> Unit {
    unit::build("phaser", config)
}

impl Unit {
    /// Renders the listed inputs, the only ones connected, as (left, right).
    pub fn run_stereo(
        &mut self,
        inputs: &[(&str, &[f32])],
        hook: &mut dyn FnMut(usize, &mut Unit),
    ) -> (Vec<f32>, Vec<f32>) {
        assert_eq!(self.m().outputs(), ["audio_left", "audio_right"]);
        let mut out = self.run_slices(inputs, hook);
        let right = out.pop().unwrap();
        (out.pop().unwrap(), right)
    }

    /// A mono source on `audio_left` only (`audio_right` unpatched).
    pub fn run_mono(&mut self, x: &[f32]) -> (Vec<f32>, Vec<f32>) {
        self.run_stereo(&[("audio_left", x)], &mut |_, _| {})
    }

    /// A mono source on `audio_left`, with per-block control writes.
    pub fn run_hooked(
        &mut self,
        x: &[f32],
        mut hook: impl FnMut(usize, &mut Unit),
    ) -> (Vec<f32>, Vec<f32>) {
        self.run_stereo(&[("audio_left", x)], &mut hook)
    }
}

/// A smooth pad: two detuned copies of a 1/n harmonic stack (12 partials) on
/// `root`, scaled so its peak is `amp`.
pub fn pad(len: usize, root: f64, amp: f32) -> Vec<f32> {
    let tau = std::f64::consts::TAU / f64::from(SR);
    let x: Vec<f32> = (0..len)
        .map(|n| {
            let t = n as f64;
            let stack = |f0: f64| {
                (1..=12)
                    .map(|k| (tau * f0 * f64::from(k) * t).sin() / f64::from(k))
                    .sum::<f64>()
            };
            (stack(root) + stack(root * 1.007)) as f32
        })
        .collect();
    let top = peak(&x);
    x.iter().map(|v| v / top * amp).collect()
}

/// Full-scale square wave of the given period in samples.
pub fn square(len: usize, period: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|n| if n % period < period / 2 { amp } else { -amp })
        .collect()
}

/// Largest step into a sample that starts a `block`-sized call.
pub fn max_edge_step(x: &[f32], block: usize) -> f32 {
    (block..x.len())
        .step_by(block)
        .fold(0.0, |m, n| m.max((x[n] - x[n - 1]).abs()))
}

/// RMS of the difference of two equal-length signals.
pub fn rms_diff(a: &[f32], b: &[f32]) -> f64 {
    let d: Vec<f32> = a.iter().zip(b).map(|(x, y)| x - y).collect();
    rms(&d)
}

pub fn mono_fold(l: &[f32], r: &[f32]) -> Vec<f32> {
    l.iter().zip(r).map(|(a, b)| (a + b) / 2.0).collect()
}

pub fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

pub fn assert_finite(x: &[f32], what: &str) {
    assert!(x.iter().all(|v| v.is_finite()), "{what} stays finite");
}
