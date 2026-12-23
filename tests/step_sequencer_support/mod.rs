//! Offline renders of a clocked step sequencer, and gate reading.

use std::ops::Range;

use fugue::RenderEngine;
use serde_json::{json, Value};

pub const RATE: u32 = 48_000;
/// 240 BPM at 48 kHz: a step (one clock beat) is 12,000 samples.
pub const BPM: f64 = 240.0;
pub const STEP: usize = 12_000;

/// Renders `json` offline for `frames` frames, as (left, right).
pub fn render(json: &str, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(1));
    engine
        .load_json(json)
        .unwrap_or_else(|err| panic!("the invention loads: {err}"));
    let mut block = vec![0.0f32; 1024];
    let (mut left, mut right) = (Vec::with_capacity(frames), Vec::with_capacity(frames));
    while left.len() < frames {
        engine.render_interleaved(&mut block).unwrap();
        for &[l, r] in block.as_chunks::<2>().0 {
            left.push(l);
            right.push(r);
        }
    }
    left.truncate(frames);
    right.truncate(frames);
    (left, right)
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

/// The samples where `gate` rises past 0.5 (the first sample counts when it
/// starts high).
pub fn rises(gate: &[f32]) -> Vec<usize> {
    (0..gate.len())
        .filter(|&i| gate[i] > 0.5 && (i == 0 || gate[i - 1] <= 0.5))
        .collect()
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
