//! What a note preview answers for small pieces.

use fugue::NotePreview;
use serde_json::{json, Value};

mod chance;
mod not_run;
mod pages;
mod range;

const SAMPLE_RATE: u32 = 44_100;

/// One clock, one voice per lane (an oscillator and an ADSR into a VCA), a
/// mixer and a dac. A lane carries its id, type, config, clock port and
/// clock input.
fn piece(bpm: f64, beats_per_bar: Option<f64>, lanes: &[Value], extra: &[Value]) -> Value {
    let mut clock = json!({ "bpm": bpm });
    if let Some(beats) = beats_per_bar {
        clock["beats_per_bar"] = beats.into();
    }
    let mut modules = vec![json!({ "id": "clock", "type": "clock", "config": clock })];
    let mut connections = Vec::new();
    for (index, lane) in lanes.iter().enumerate() {
        let id = lane["id"].as_str().unwrap();
        modules.push(json!({ "id": id, "type": lane["type"], "config": lane["config"] }));
        connections.push(json!({
            "from": "clock", "from_port": lane["clock_port"],
            "to": id, "to_port": lane["clock_input"],
        }));
        let (osc, env, vca) = (
            format!("{id}_osc"),
            format!("{id}_env"),
            format!("{id}_vca"),
        );
        modules
            .push(json!({ "id": osc, "type": "oscillator", "config": { "waveform": "sawtooth" } }));
        modules.push(json!({ "id": env, "type": "adsr", "config": { "attack": 0.01, "decay": 0.1, "sustain": 0.6, "release": 0.15 } }));
        modules.push(json!({ "id": vca, "type": "vca" }));
        connections.extend([
            json!({ "from": id, "from_port": "frequency", "to": osc, "to_port": "frequency" }),
            json!({ "from": id, "from_port": "gate", "to": env, "to_port": "gate" }),
            json!({ "from": osc, "from_port": "audio", "to": vca, "to_port": "audio" }),
            json!({ "from": env, "from_port": "envelope", "to": vca, "to_port": "level" }),
            json!({ "from": vca, "from_port": "audio", "to": "mixer", "to_port": format!("audio.{index}") }),
        ]);
    }
    modules.push(json!({
        "id": "mixer", "type": "mixer",
        "config": { "channel_count": lanes.len(), "levels": vec![0.5; lanes.len()], "master": 0.8 },
    }));
    modules.push(json!({ "id": "dac", "type": "dac" }));
    connections.extend([
        json!({ "from": "mixer", "from_port": "audio_left", "to": "dac", "to_port": "audio_left" }),
        json!({ "from": "mixer", "from_port": "audio_right", "to": "dac", "to_port": "audio_right" }),
    ]);
    modules.extend(extra.iter().cloned());
    json!({ "version": "1.0.0", "title": "preview test", "modules": modules, "connections": connections })
}

fn step_lane(id: &str, pattern: Value, clock_port: &str) -> Value {
    let steps = pattern.as_array().unwrap().len();
    json!({
        "id": id, "type": "step_sequencer", "clock_port": clock_port, "clock_input": "clock",
        "config": { "root_note": 48, "step_count": steps, "gate_length": 0.5, "pattern": pattern },
    })
}

fn cell_lane(id: &str, cell: Value, clock_port: &str) -> Value {
    let steps = cell.as_array().unwrap().len();
    json!({
        "id": id, "type": "cell_sequencer", "clock_port": clock_port, "clock_input": "clock",
        "config": { "root_note": 60, "step_count": steps, "gate_length": 0.9, "start_cell": 0, "cells": [cell] },
    })
}

/// The step sequencer example's bass line: 9 notes in 16 steps.
fn bass(extra: &[Value]) -> Value {
    let pattern = json!([
        { "note": 0, "gate_length": 0.8 }, { "note": null }, { "note": 0, "gate_length": 0.3 }, { "note": null },
        { "note": 0, "gate_length": 0.8 }, { "note": null }, { "note": 7, "gate_length": 0.5 }, { "note": null },
        { "note": 0, "gate_length": 0.8 }, { "note": null }, { "note": 0, "gate_length": 0.3 }, { "note": 5, "gate_length": 0.5 },
        { "note": 0, "gate_length": 0.8 }, { "note": null }, { "note": 3, "gate_length": 0.5 }, { "note": null },
    ]);
    piece(120.0, None, &[step_lane("seq", pattern, "beat")], extra)
}

fn raw(document: &Value, request: Value) -> Result<String, String> {
    NotePreview::run(&document.to_string(), &request.to_string(), SAMPLE_RATE)
}

fn answer(document: &Value, request: Value) -> Value {
    serde_json::from_str(&raw(document, request).unwrap()).unwrap()
}

fn notes(answer: &Value) -> Vec<Value> {
    answer["notes"].as_array().unwrap().clone()
}
