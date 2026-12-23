//! Offline renders of a clocked step sequencer, and gate reading.

use std::ops::Range;

use serde_json::{json, Value};

#[path = "../support/offline.rs"]
pub mod offline;
#[path = "../support/signal.rs"]
mod signal;

pub use signal::rises;

/// 240 BPM at 48 kHz: a step (one clock beat) is 12,000 samples.
pub const BPM: f64 = 240.0;
pub const STEP: usize = 12_000;

/// Renders `json` offline for `frames` frames, as (left, right).
pub fn render(json: &str, frames: usize) -> (Vec<f32>, Vec<f32>) {
    offline::render(&mut offline::engine_from(json, Some(1)), frames)
}

/// A document of `modules` and `connections` (each `[from, port, to, port]`).
pub fn document(modules: Vec<Value>, connections: &[[&str; 4]]) -> String {
    let connections: Vec<Value> = connections
        .iter()
        .map(|[from, from_port, to, to_port]| {
            json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
        })
        .collect();
    json!({ "version": "1.0.0", "modules": modules, "connections": connections }).to_string()
}

pub fn clock() -> Value {
    json!({ "id": "clock", "type": "clock", "config": { "bpm": BPM } })
}

pub fn dac() -> Value {
    json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } })
}

/// The gate's high runs, as `start..end` (`end` is the first low sample).
pub fn runs(gate: &[f32]) -> Vec<Range<usize>> {
    rises(gate)
        .into_iter()
        .map(|start| {
            let end = (start..gate.len())
                .find(|&i| gate[i] <= 0.5)
                .unwrap_or(gate.len());
            start..end
        })
        .collect()
}
