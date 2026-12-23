//! Shared rig: building the module, driving inputs, and measurement helpers.

use super::*;
use fugue::ControlMeta;

#[path = "../support/signal.rs"]
mod signal;
#[path = "../support/unit.rs"]
mod unit;

pub use signal::{fft, max_step, rises};
use unit::Input;
pub use unit::{Unit, SR};

pub const SRF: f64 = SR as f64;

/// The four outputs, `contour.0` to `contour.3`.
pub type Out = [Vec<f32>; 4];

pub fn contour(config: Value) -> Unit {
    let mut unit = unit::build("contour", config);
    unit.block = 256;
    unit
}

/// Position of option `name` in choice control `key`.
pub fn option_position(controls: &[ControlMeta], key: &str, name: &str) -> f32 {
    let meta = controls
        .iter()
        .find(|c| c.key == key)
        .unwrap_or_else(|| panic!("control {key} is declared"));
    let ControlKind::String { options: Some(o) } = &meta.kind else {
        panic!("{key} is a choice control, got {:?}", meta.kind);
    };
    o.iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("{key} has option {name}, has {o:?}")) as f32
}

impl Unit {
    pub fn choose(&mut self, key: &str, name: &str) {
        let position = option_position(&self.m().controls(), key, name);
        self.set(key, position);
    }

    /// Renders `frames` frames, feeding each named input from `inputs` at the
    /// module's running sample position (so signals span several calls).
    pub fn render(&mut self, frames: usize, inputs: &[(&str, &[f32])]) -> Out {
        let signals: Vec<_> = (inputs.iter())
            .map(|&(name, x)| (name, move |t: usize| x[t]))
            .collect();
        let inputs: Vec<Input> = (signals.iter())
            .map(|(name, signal)| (*name, signal as &dyn Fn(usize) -> f32))
            .collect();
        let outs = ["contour.0", "contour.1", "contour.2", "contour.3"].map(|n| self.output(n));
        let mut played = self.run(frames, &inputs);
        outs.map(|port| std::mem::take(&mut played[port]))
    }
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn f32(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// 1 from `from` up to (not including) `to`, else 0.
pub fn gate(len: usize, from: usize, to: usize) -> Vec<f32> {
    (0..len).map(|i| f32::from(i >= from && i < to)).collect()
}

/// Gates `width` samples long every `period` samples, the first at sample 0.
pub fn pulse_train(len: usize, period: usize, width: usize) -> Vec<f32> {
    (0..len).map(|i| f32::from(i % period < width)).collect()
}

/// Indices (>= 1) where a ramp restarts: a local minimum after a fall.
pub fn cycle_starts(x: &[f32]) -> Vec<usize> {
    (1..x.len() - 1)
        .filter(|&i| x[i - 1] > x[i] && x[i + 1] >= x[i])
        .collect()
}
