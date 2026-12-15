//! A voice whose notes a sustain pedal holds plays the same resting or not:
//! with the pedal down, with it lifted while notes ring, and with a pedal
//! input that moves while it holds.

use serde_json::{json, Value};

use super::rest_tests::{biggest_difference, engine, BLOCK};
use crate::Invention;

/// A key, through a pedal, striking strings that ring down quickly
/// undamped and stop at once when damped.
fn pedaled_voice() -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "strings", "type": "struck_string",
              "config": { "decay": 0.0, "release": 0.02 } }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "strings", "to_port": "gate" }
        ],
        "inputs": [
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "out", "from": "strings", "from_port": "audio" }]
    })
}

/// The voice keyed once every eight seconds, briefly, its pedal from an
/// LFO's unipolar output, `waveform` at `rate` Hz.
fn piece(waveform: &str, rate: f32) -> Invention {
    let mut pattern = vec![json!({ "note": 0 })];
    pattern.resize(32, json!({ "note": null }));
    let key = json!({ "step_count": 32, "gate_length": 0.2, "pattern": pattern });
    serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "voice", "definition": pedaled_voice() }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "key", "type": "step_sequencer", "config": key },
            { "id": "pedal", "type": "lfo", "config": { "rate": rate, "waveform": waveform } },
            { "id": "v", "type": "voice" },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "clock", "from_port": "beat_x2", "to": "key", "to_port": "clock" },
            { "from": "key", "from_port": "gate", "to": "v", "to_port": "gate" },
            { "from": "pedal", "from_port": "unipolar", "to": "v", "to_port": "pedal" },
            { "from": "v", "from_port": "out", "to": "dac", "to_port": "audio_left" }
        ]
    }))
    .unwrap()
}

/// What `piece` plays over `blocks` blocks, resting or not and retiring
/// no tail, and how many blocks the voice rested through.
fn render(piece: &Invention, resting: bool, blocks: usize) -> (Vec<f32>, usize) {
    let mut engine = engine(piece, resting);
    engine.set_retiring(false);
    let (mut out, mut rested) = (Vec::new(), 0);
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..blocks {
        engine.render_interleaved(&mut block).unwrap();
        out.extend(block.iter().step_by(2));
        rested += engine.resting_instances();
    }
    (out, rested)
}

/// Sixteen seconds of `piece`, resting and not: identical, and how many
/// blocks the voice rested through.
fn plays_the_same(piece: &Invention) -> usize {
    let blocks = 6_000;
    let (resting, rested) = render(piece, true, blocks);
    let (awake, _) = render(piece, false, blocks);
    assert!(resting.iter().any(|x| *x != 0.0), "it plays");
    assert_eq!(biggest_difference(&resting, &awake), 0.0);
    assert_eq!(resting, awake);
    rested
}

#[test]
fn a_note_the_pedal_holds_plays_the_same_resting_or_not() {
    // A square wave this slow holds the pedal down throughout.
    let rested = plays_the_same(&piece("square", 0.001));
    assert!(
        rested > 0,
        "the voice rests while the pedal holds a rung-down note"
    );
}

#[test]
fn a_pedal_lifted_while_notes_ring_plays_the_same_resting_or_not() {
    // Down for 1.43 s, up for as long: lifted at a different point of each
    // note's ring.
    let rested = plays_the_same(&piece("square", 0.35));
    assert!(rested > 0, "the voice rests once its notes are released");
}

#[test]
fn a_pedal_that_moves_while_it_holds_plays_the_same_resting_or_not() {
    // Down by an amount that never stops changing.
    plays_the_same(&piece("sine", 3.0));
}
