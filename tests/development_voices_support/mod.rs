//! Pieces with a pad instance playing several voices, written with
//! `voice_count` and wired by hand, and the renders they are compared by.

#![allow(dead_code)]

use fugue::RenderEngine;
use serde_json::{json, Value};

pub const RATE: u32 = 48_000;
/// The largest difference two renders may have to sound the same: -120 dBFS.
pub const SAME: f32 = 1.0e-6;

/// The bundled pad's voice, with `extra` exposed controls.
pub fn pad_voice(extra: &[Value]) -> Value {
    let mut voice: Value =
        serde_json::from_str(include_str!("../fixtures/voices/pad_voice.json")).unwrap();
    let controls = voice["controls"].as_array_mut().unwrap();
    controls.extend(extra.iter().cloned());
    voice
}

fn developments(extra: &[Value]) -> Value {
    json!([{ "name": "pad", "definition": pad_voice(extra) }])
}

/// The eight-note arpeggio of the finding's eight-voice pad.
fn sequencer() -> Value {
    json!({ "id": "seq", "type": "step_sequencer", "config": {
        "root_note": 48, "step_count": 8, "gate_length": 0.9,
        "pattern": [{"note": 0}, {"note": 4}, {"note": 7}, {"note": 11},
                    {"note": 14}, {"note": 7}, {"note": 4}, {"note": 2}]
    }})
}

/// C4, E4 and C4 again, a short gate each, so the first C4 still rings.
fn strikes() -> Value {
    json!({ "id": "seq", "type": "step_sequencer", "config": {
        "root_note": 60, "step_count": 3, "gate_length": 0.5,
        "pattern": [{"note": 0}, {"note": 4}, {"note": 0}]
    }})
}

fn ends(modules: &mut Vec<Value>, connections: &mut Vec<Value>, from: (&str, &str)) {
    modules.push(json!({ "id": "mix", "type": "mixer",
        "config": { "channel_count": 1, "levels": [0.15], "master": 0.8 } }));
    modules.push(json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } }));
    connections
        .push(json!({ "from": from.0, "from_port": from.1, "to": "mix", "to_port": "audio.0" }));
    for side in ["audio_left", "audio_right"] {
        connections.push(json!({ "from": "mix", "from_port": side, "to": "dac", "to_port": side }));
    }
}

fn piece(sequencer: Value, voices: usize, config: Value, extra: &[Value]) -> Value {
    let mut config = config;
    config["voice_count"] = json!(voices);
    let mut modules = vec![
        json!({ "id": "clock", "type": "clock", "config": { "bpm": 72 } }),
        sequencer,
        json!({ "id": "pad", "type": "pad", "config": config }),
    ];
    let mut connections = vec![
        json!({ "from": "clock", "from_port": "beat", "to": "seq", "to_port": "clock" }),
        json!({ "from": "seq", "from_port": "frequency", "to": "pad", "to_port": "frequency" }),
        json!({ "from": "seq", "from_port": "gate", "to": "pad", "to_port": "gate" }),
    ];
    ends(&mut modules, &mut connections, ("pad", "audio"));
    json!({ "version": "1.0.0", "developments": developments(extra),
            "modules": modules, "connections": connections })
}

fn piece_by_hand(sequencer: Value, voices: usize, config: Value, extra: &[Value]) -> Value {
    let mut allocator = json!({ "voice_count": voices });
    let mut config = config;
    if let Some(reuse) = config.as_object_mut().unwrap().remove("reuse_pitch") {
        allocator["reuse_pitch"] = reuse;
    }
    let mut modules = vec![
        json!({ "id": "clock", "type": "clock", "config": { "bpm": 72 } }),
        sequencer,
        json!({ "id": "divisi", "type": "divisi", "config": allocator }),
    ];
    let mut connections = vec![
        json!({ "from": "clock", "from_port": "beat", "to": "seq", "to_port": "clock" }),
        json!({ "from": "seq", "from_port": "frequency", "to": "divisi", "to_port": "frequency" }),
        json!({ "from": "seq", "from_port": "gate", "to": "divisi", "to_port": "gate" }),
    ];
    for v in 0..voices {
        let id = format!("pad{v}");
        modules.push(json!({ "id": id, "type": "pad", "config": config }));
        for port in ["frequency", "gate"] {
            connections.push(
                json!({ "from": "divisi", "from_port": format!("{port}.{v}"),
                                     "to": id, "to_port": port }),
            );
        }
        connections.push(json!({ "from": id, "from_port": "audio",
                                 "to": "voices", "to_port": format!("audio.{v}") }));
    }
    modules.push(json!({ "id": "voices", "type": "mixer", "config": {
        "channel_count": voices, "levels": vec![1; voices], "master": 1 } }));
    ends(&mut modules, &mut connections, ("voices", "audio_left"));
    json!({ "version": "1.0.0", "developments": developments(extra),
            "modules": modules, "connections": connections })
}

/// The arpeggio on a pad playing `voices`, written with `voice_count`;
/// `config` is the instance's own, `extra` controls the voice exposes.
pub fn written(voices: usize, config: Value, extra: &[Value]) -> Value {
    piece(sequencer(), voices, config, extra)
}

/// [`written`]'s twin, wired by hand: each voice takes `config`.
pub fn hand_wired(voices: usize, config: Value, extra: &[Value]) -> Value {
    piece_by_hand(sequencer(), voices, config, extra)
}

pub fn strikes_written(voices: usize, config: Value) -> Value {
    piece(strikes(), voices, config, &[])
}

pub fn strikes_hand_wired(voices: usize, config: Value) -> Value {
    piece_by_hand(strikes(), voices, config, &[])
}

pub fn engine(document: &Value) -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    engine
        .load_json(&document.to_string())
        .unwrap_or_else(|error| panic!("loads: {error}"));
    engine
}

/// `seconds` of interleaved stereo.
pub fn render(engine: &mut RenderEngine, seconds: f32) -> Vec<f32> {
    let mut out = vec![0.0; (seconds * RATE as f32) as usize * 2];
    engine.render_interleaved(&mut out).unwrap();
    out
}

pub fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
}

fn difference(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .fold(0.0, |peak, (a, b)| peak.max((a - b).abs()))
}

pub fn assert_matches(a: &[f32], b: &[f32]) {
    let peak = difference(a, b);
    assert!(peak < SAME, "the renders differ by a peak of {peak}");
}

pub fn differs(a: &[f32], b: &[f32]) -> bool {
    difference(a, b) > 1.0e-3
}

/// Whether `text` names a module the voices' wrapper makes.
pub fn names_generated(text: &str) -> bool {
    let numbered = |prefix: &str| {
        text.match_indices(prefix).any(|(at, _)| {
            (text[at + prefix.len()..].bytes().next()).is_some_and(|b| b.is_ascii_digit())
        })
    };
    text.contains("\"div\"") || text.contains("'div'") || numbered("voice") || numbered("sum")
}
