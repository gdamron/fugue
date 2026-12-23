//! Renders a piece with resting on or off, so a suite can check that a
//! voice at rest changes nothing that is heard.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::path::Path;

use fugue::{Invention, RenderEngine};
use serde_json::{json, Value};

#[path = "document.rs"]
mod document;
#[path = "signal.rs"]
pub mod signal;
#[path = "wav.rs"]
mod wav;

pub use document::wire;

pub const RATE: u32 = 48_000;
pub const BLOCK: usize = 128;

/// The path of a 48 kHz mono recording of `samples`, in the folder cargo
/// keeps for test files. Named by its content and put there whole, so tests
/// running at once can share it.
pub fn recording(samples: &[f32]) -> String {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = folder.join(format!("{:016x}.wav", signal::hash(samples)));
    if !path.exists() {
        let whole = tempfile::NamedTempFile::new_in(folder).unwrap();
        wav::write(whole.path(), samples.iter().copied());
        // A test running beside this one may have put it there first.
        let _ = whole.persist_noclobber(&path);
        assert!(path.exists(), "written to {}", path.display());
    }
    path.to_str().unwrap().to_string()
}

/// The path of a 0.3 s decaying tone.
pub fn tone() -> String {
    let samples = (0..RATE as usize * 3 / 10).map(|n| {
        let t = n as f32 / RATE as f32;
        (t * 330.0 * std::f32::consts::TAU).sin() * (-t * 12.0).exp() * 0.5
    });
    recording(&samples.collect::<Vec<_>>())
}

/// Four voices of `voice`, one playing a short note every `seconds`: the
/// `notes` in turn, in semitones from middle C.
pub fn piece(voice: Value, seconds: usize, notes: &[i64]) -> Invention {
    let mut pattern = vec![json!({ "note": null }); seconds * 4 * notes.len()];
    for (step, note) in pattern.iter_mut().step_by(seconds * 4).zip(notes) {
        *step = json!({ "note": note });
    }
    let pitched = voice["inputs"].as_array().unwrap().len() > 1;
    let mut connections = vec![
        wire("clock.beat_x2", "seq.clock"),
        wire("seq.gate", "voices.gate"),
        wire("voices.audio", "dac.audio_left"),
    ];
    if pitched {
        connections.push(wire("seq.frequency", "voices.frequency"));
    }
    let piece = json!({
        "version": "1.0.0",
        "developments": [{ "name": "played", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "seq", "type": "step_sequencer", "config": { "root_note": 60,
                "step_count": pattern.len(), "gate_length": 0.4, "pattern": pattern } },
            { "id": "voices", "type": "played", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": connections
    });
    Invention::from_json(&piece.to_string()).unwrap()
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
