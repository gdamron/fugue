//! A piece rendered by the offline engine.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use fugue::{ControlValue, RenderEngine};
use serde_json::Value;

pub const RATE: u32 = 48_000;

/// Loads `doc` into a fresh engine.
pub fn engine(doc: &Value) -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    (engine.load_json(&doc.to_string())).unwrap_or_else(|e| panic!("loads offline: {e}\n{doc:#}"));
    engine
}

/// Renders `frames` frames, both channels interleaved.
pub fn interleaved(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    engine.render_interleaved(&mut out).expect("renders");
    out
}

/// Renders `frames` frames, as (left, right).
pub fn render(engine: &mut RenderEngine, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let out = interleaved(engine, frames);
    out.as_chunks::<2>().0.iter().map(|&[l, r]| (l, r)).unzip()
}

pub fn set(engine: &RenderEngine, module: &str, key: &str, value: impl Into<ControlValue>) {
    (engine.set_control(module, key, value.into()))
        .unwrap_or_else(|err| panic!("{module}.{key} accepts the value: {err}"));
}
