//! Rendering a piece across an edit, and how evenly its output moves.

use serde_json::{json, Value};

use crate::RenderEngine;

/// Ten milliseconds at the tests' 48 kHz.
pub(in crate::invention::graph) const RAMP: usize = 480;

/// A still square wave: a constant 1 for the first seconds.
pub(in crate::invention::graph) fn still(id: &str) -> Value {
    json!({ "id": id, "type": "oscillator",
            "config": { "frequency": 0.001, "waveform": "square" } })
}

/// `modules` and `connections` with a dac, in blocks of 128 frames.
pub(in crate::invention::graph) fn engine(modules: Value, connections: Value) -> RenderEngine {
    let mut modules = modules.as_array().unwrap().clone();
    modules.push(json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } }));
    let invention = json!({ "version": "1.0.0", "modules": modules, "connections": connections });
    let mut engine = RenderEngine::new(48_000);
    engine.set_block_size(128);
    engine.load_json(&invention.to_string()).unwrap();
    engine
}

/// The left channel of the next `frames` frames.
pub(in crate::invention::graph) fn render(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    engine.render_interleaved(&mut out).unwrap();
    out.chunks(2).map(|frame| frame[0]).collect()
}

/// The largest change from one frame to the next, `before` the first.
pub(in crate::invention::graph) fn largest_step(before: f32, out: &[f32]) -> f32 {
    let mut last = before;
    let mut largest = 0.0f32;
    for &x in out {
        largest = largest.max((x - last).abs());
        last = x;
    }
    largest
}

/// Whether `x` is `to`, but for rounding: a still square plays 1 less an
/// ulp.
pub(in crate::invention::graph) fn near(x: f32, to: f32) -> bool {
    (x - to).abs() < 1e-6
}

/// `out` moves evenly from `from` to `to` over the ramp, and stays.
pub(in crate::invention::graph) fn assert_ramps(from: f32, to: f32, out: &[f32]) {
    let even = (to - from).abs() / RAMP as f32;
    let largest = largest_step(from, out);
    assert!(largest <= even * 1.01, "largest step {largest} past {even}");
    let half = (from + to) / 2.0;
    assert!(
        (out[RAMP / 2 - 1] - half).abs() < 0.01,
        "no ramp: {:?}",
        &out[..4]
    );
    for (i, &x) in out.iter().enumerate().skip(RAMP - 1) {
        assert!(near(x, to), "frame {i}: {x}, not at {to}");
    }
}
