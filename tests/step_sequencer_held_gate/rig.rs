//! A sequencer playing one pattern, and checks of its gate.

use std::ops::Range;

use serde_json::{json, Value};

#[path = "../step_sequencer_support/mod.rs"]
mod support;

pub use support::*;

pub const TOLERANCE: f32 = 1e-5;

/// A step sequencer `seq` playing `pattern` (root 60, default gate 0.5),
/// with `extra` config merged in.
pub fn sequencer(pattern: Value, extra: Value) -> Value {
    let mut config = json!({
        "root_note": 60,
        "step_count": pattern.as_array().unwrap().len(),
        "gate_length": 0.5,
        "pattern": pattern,
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    json!({ "id": "seq", "type": "step_sequencer", "config": config })
}

/// Renders a clocked sequencer for `steps` clock steps (plus a little),
/// returning `(seq.<port>, clock edges)`: the sample each clock beat rises
/// on, which is the sample the sequencer starts that step.
pub fn play(pattern: Value, extra: Value, port: &str, steps: usize) -> (Vec<f32>, Vec<usize>) {
    let json = document(
        vec![clock(), sequencer(pattern, extra), dac()],
        &[
            ["clock", "beat", "seq", "clock"],
            ["seq", port, "dac", "audio_left"],
            ["clock", "beat", "dac", "audio_right"],
        ],
    );
    let (signal, beat) = render(&json, steps * STEP + STEP / 2);
    (signal, rises(&beat))
}

/// Asserts the gate is high on every sample of `range`.
pub fn assert_high(gate: &[f32], range: Range<usize>, what: &str) {
    if let Some(i) = range.clone().find(|&i| gate[i] <= 0.5) {
        panic!(
            "{what}: the gate is low at sample {i}, inside {range:?} where it should hold \
             (runs: {:?})",
            runs(gate)
        );
    }
}

/// Asserts the gate is low on every sample of `range`.
pub fn assert_low(gate: &[f32], range: Range<usize>, what: &str) {
    if let Some(i) = range.clone().find(|&i| gate[i] > 0.5) {
        panic!(
            "{what}: the gate is high at sample {i}, inside {range:?} where it should be low \
             (runs: {:?})",
            runs(gate)
        );
    }
}

/// Asserts `signal` reads `want` on every sample of `range`.
pub fn assert_value(signal: &[f32], range: Range<usize>, want: f32, what: &str) {
    let off = signal[range.clone()]
        .iter()
        .position(|&value| (value - want).abs() > TOLERANCE);
    if let Some(offset) = off {
        let i = range.start + offset;
        panic!("{what}: {} at sample {i}, want {want}", signal[i]);
    }
}
