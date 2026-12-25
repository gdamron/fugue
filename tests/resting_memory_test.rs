//! A voice holding a memory renders bit for bit as it does with resting
//! off, a store that comes after a long silence included.

#[path = "support/resting.rs"]
mod resting;

use serde_json::json;

use resting::{assert_same, blocks_rested, piece, render, wire};

/// The voice's envelope is scaled by what a memory took as the note began:
/// nothing until then.
#[test]
fn a_voice_with_a_memory_rests_between_notes_and_sounds_the_same() {
    let voice = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "level", "type": "memory", "config": { "value": 0.5 } },
            { "id": "env", "type": "adsr", "config": { "attack": 0.005, "release": 0.1 } },
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } },
            { "id": "scaled", "type": "vca" },
            { "id": "vca", "type": "vca" }
        ],
        "connections": [
            wire("sus.gate", "env.gate"),
            wire("sus.gate", "level.store"),
            wire("env.envelope", "vca.level"),
            wire("level.stored", "scaled.level"),
            wire("osc.audio", "scaled.audio"),
            wire("scaled.audio", "vca.audio")
        ],
        "inputs": [
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "frequency", "to": "osc", "to_port": "frequency" }
        ],
        "outputs": [{ "name": "audio", "from": "vca", "from_port": "audio" }]
    });
    let piece = piece(voice, 2, &[0, 7]);
    let (awake, _) = render(&piece, false, 9.0);
    let (rested, resting) = render(&piece, true, 9.0);
    assert_same("a voice with a memory", &rested, &awake);
    assert!(blocks_rested(&resting) > 0, "it never rested");
    assert!(awake.iter().any(|s| s.abs() > 0.1), "it never sounded");
}
