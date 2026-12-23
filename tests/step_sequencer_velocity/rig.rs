//! A sequencer with two of its signals probed, and checks of its velocity.

use serde_json::{json, Value};

#[path = "../step_sequencer_support/mod.rs"]
mod support;

pub use support::offline::RATE;
pub use support::*;

/// Values written through the device clamp: 1.0 reads back a hair below.
pub const TOLERANCE: f32 = 1e-5;

/// A step sequencer `seq` with `config`.
pub fn sequencer(config: Value) -> Value {
    json!({ "id": "seq", "type": "step_sequencer", "config": config })
}

/// A sequencer on the clock with two of its signals sent straight to the
/// dac: `left` from `seq.<left>` and `right` from `<right module>.<port>`.
pub fn probe(config: Value, left: &str, right: (&str, &str)) -> String {
    document(
        vec![clock(), sequencer(config), dac()],
        &[
            ["clock", "beat", "seq", "clock"],
            ["seq", left, "dac", "audio_left"],
            [right.0, right.1, "dac", "audio_right"],
        ],
    )
}

/// Asserts the velocity signal changes only on samples where the gate rises.
pub fn assert_changes_only_at_onsets(velocity: &[f32], gate: &[f32], what: &str) {
    let onsets = rises(gate);
    for i in 1..velocity.len() {
        if (velocity[i] - velocity[i - 1]).abs() > TOLERANCE {
            assert!(
                onsets.binary_search(&i).is_ok(),
                "{what}: velocity moved from {} to {} at sample {i}, where no gate rises \
                 (gate {} -> {})",
                velocity[i - 1],
                velocity[i],
                gate[i - 1],
                gate[i],
            );
        }
    }
}

pub fn assert_near(got: f32, want: f32, what: &str) {
    assert!(
        (got - want).abs() <= TOLERANCE,
        "{what}: got {got}, want {want}"
    );
}
