//! Renders a piece with resting on or off, so a suite can check that a
//! voice at rest changes nothing that is heard.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::OnceLock;

use fugue::{Invention, RenderEngine};
use serde_json::{json, Value};

#[path = "wav.rs"]
pub mod wav;

pub const RATE: u32 = 48_000;
pub const BLOCK: usize = 128;

/// A connection written `module.port` to `module.port`.
pub fn wire(from: &str, to: &str) -> Value {
    let (from, from_port) = from.split_once('.').unwrap();
    let (to, to_port) = to.split_once('.').unwrap();
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// The path of a 0.3 s decaying tone, written once for the test process.
pub fn tone() -> &'static str {
    static PATH: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = PATH.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let samples = (0..RATE as usize * 3 / 10).map(|n| {
            let t = n as f32 / RATE as f32;
            (t * 330.0 * std::f32::consts::TAU).sin() * (-t * 12.0).exp() * 0.5
        });
        wav::write(&path, samples);
        (dir, path)
    });
    path.to_str().unwrap()
}

/// A seeded engine at `RATE`.
pub fn engine() -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    engine
}

/// `seconds` of `piece`, interleaved, and how many instances rested after
/// each block.
pub fn render(piece: &Invention, resting: bool, seconds: f64) -> (Vec<f32>, Vec<usize>) {
    let mut engine = engine();
    engine.set_resting(resting);
    render_with(engine, piece, seconds)
}

/// As [`render`], on an `engine` set up by the caller.
pub fn render_with(
    mut engine: RenderEngine,
    piece: &Invention,
    seconds: f64,
) -> (Vec<f32>, Vec<usize>) {
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), Vec::new());
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..block_at(seconds) {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested.push(engine.resting_instances());
    }
    (out, rested)
}

/// The block index at `seconds`.
pub fn block_at(seconds: f64) -> usize {
    (seconds * f64::from(RATE)) as usize / BLOCK
}

/// The blocks some instance rested through.
pub fn blocks_rested(rested: &[usize]) -> usize {
    rested.iter().filter(|&&n| n > 0).count()
}

/// Panics unless two renders of `name` match bit for bit.
pub fn assert_same(name: &str, on: &[f32], off: &[f32]) {
    assert_eq!(on.len(), off.len(), "{name} renders as long resting");
    let first = (on.iter().zip(off)).position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(first, None, "{name} differs resting");
}
