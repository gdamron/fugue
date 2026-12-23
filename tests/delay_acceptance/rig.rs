//! Shared rig: the delay driven directly, invention rendering, signal metrics.

use super::*;

#[path = "../support/document.rs"]
mod document;
#[path = "../support/offline.rs"]
mod offline;
#[path = "../support/signal.rs"]
mod signal;
#[path = "../support/unit.rs"]
mod unit;

pub use document::conn;
pub use offline::{engine, render, set};
pub use signal::{max_step, noise, peak, rises_past, sine, upward_crossings};
pub use unit::{Unit, SR};

pub const BLOCK: usize = 128;

pub fn try_delay(config: Value) -> Result<Unit, String> {
    unit::try_build("delay", config)
}

pub fn delay(config: Value) -> Unit {
    unit::build("delay", config)
}

impl Unit {
    pub fn render(&mut self, input: &[f32]) -> Vec<f32> {
        self.hooked(input, |_, _| {})
    }

    /// Renders `input`, `hook(frame, self)` running before the block that
    /// starts at `frame`.
    pub fn hooked(&mut self, input: &[f32], mut hook: impl FnMut(usize, &mut Unit)) -> Vec<f32> {
        self.run_slices(&[("audio", input)], &mut hook)
            .swap_remove(0)
    }
}

/// Silence with the given (position, amplitude) impulses.
pub fn impulses(len: usize, at: &[(usize, f32)]) -> Vec<f32> {
    let mut x = vec![0.0; len];
    for &(pos, amp) in at {
        x[pos] = amp;
    }
    x
}

/// Every sample above 1e-4, as (position, value).
pub fn nonzero(x: &[f32]) -> Vec<(usize, f32)> {
    let hits = x.iter().enumerate().filter(|(_, v)| v.abs() > 1e-4);
    hits.map(|(i, &v)| (i, v)).collect()
}

/// An invention that sends `source` to the left output (dry) and through the
/// delay `d` (built from `delay_config`) to the right.
pub fn tap_doc(source: Value, source_port: &str, delay_config: Value) -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            source,
            { "id": "d", "type": "delay", "config": delay_config },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            conn("src", source_port, "dac", "audio_left"),
            conn("src", source_port, "d", "audio"),
            conn("d", "audio", "dac", "audio_right")
        ]
    })
}

pub fn noise_source(level: f64) -> Value {
    json!({ "id": "src", "type": "noise", "config": { "seed": 7, "level": level } })
}

/// Asserts that the only samples above 1e-4 are `want` (position, amplitude),
/// amplitudes within 1e-3. Positions are exact.
pub fn assert_hits(out: &[f32], want: &[(usize, f32)]) {
    let got = nonzero(out);
    let same = got.len() == want.len()
        && got
            .iter()
            .zip(want)
            .all(|(g, w)| g.0 == w.0 && (g.1 - w.1).abs() < 1e-3);
    assert!(same, "echoes {got:?} differ from expected {want:?}");
}
