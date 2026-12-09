//! What must keep its voice awake does: a voice holding a random source, or
//! a module that makes events of its own, never rests, and renders bit for
//! bit the same with resting on and off. Resting is on when an engine is
//! never told about it, for sample voices as for others, and a type that
//! says nothing about resting keeps its voice awake.

use std::path::PathBuf;
use std::sync::OnceLock;

use fugue::{InputBounds, Invention, ModuleRegistry, RenderEngine, Skip, Unbounded};
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// A connection written `module.port` to `module.port`.
fn wire(from: &str, to: &str) -> Value {
    let (from, from_port) = from.split_once('.').unwrap();
    let (to, to_port) = to.split_once('.').unwrap();
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// A voice: its gate held by `sus` into an envelope on `vca`, its output,
/// a sawtooth `osc` pitched by the note unless `wires` pitch it, and
/// `modules` wired by `wires`.
fn voice(modules: Vec<Value>, wires: &[(&str, &str)]) -> Value {
    let mut all = vec![
        json!({ "id": "sus", "type": "sustain" }),
        json!({ "id": "env", "type": "adsr", "config": { "attack": 0.005, "release": 0.1 } }),
        json!({ "id": "vca", "type": "vca" }),
        json!({ "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } }),
    ];
    all.extend(modules);
    let mut connections = vec![
        wire("sus.gate", "env.gate"),
        wire("env.envelope", "vca.level"),
    ];
    connections.extend(wires.iter().map(|(from, to)| wire(from, to)));
    let pitched = wires.iter().any(|(_, to)| *to == "osc.frequency");
    let mut inputs = vec![json!({ "name": "gate", "to": "sus", "to_port": "gate" })];
    if !pitched {
        inputs.push(json!({ "name": "frequency", "to": "osc", "to_port": "frequency" }));
    }
    json!({ "version": "1.0.0", "modules": all, "connections": connections, "inputs": inputs,
        "outputs": [{ "name": "audio", "from": "vca", "from_port": "audio" }] })
}

/// `module`, stepped by the voice's gate on `clock_in`, picks the pitch
/// from its output `port`.
fn pitched_by(module: Value, clock_in: &str, port: &str) -> Value {
    let id = module["id"].as_str().unwrap().to_string();
    voice(
        vec![module],
        &[
            ("sus.gate", clock_in),
            (&format!("{id}.{port}"), "osc.frequency"),
            ("osc.audio", "vca.audio"),
        ],
    )
}

/// The sawtooth into the vca, beside `modules` wired by `wires`.
fn beside(modules: Vec<Value>, wires: &[(&str, &str)]) -> Value {
    let mut all = vec![("osc.audio", "vca.audio")];
    all.extend_from_slice(wires);
    voice(modules, &all)
}

/// Four voices of `voice`, a 0.2 s note every two seconds.
fn piece(voice: Value) -> Invention {
    let mut pattern = vec![json!({ "note": null }); 8];
    pattern[0] = json!({ "note": 0 });
    let pitched = voice["inputs"].as_array().unwrap().len() > 1;
    let mut connections = vec![
        wire("clock.beat_x2", "seq.clock"),
        wire("seq.gate", "voices.gate"),
        wire("voices.audio", "dac.audio_left"),
    ];
    if pitched {
        connections.push(wire("seq.frequency", "voices.frequency"));
    }
    let piece = json!({ "version": "1.0.0",
        "developments": [{ "name": "held", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "seq", "type": "step_sequencer", "config": { "root_note": 60,
                "step_count": 8, "gate_length": 0.4, "pattern": pattern } },
            { "id": "voices", "type": "held", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": connections });
    Invention::from_json(&piece.to_string()).unwrap()
}

/// Eight seconds of `piece`, resting as `resting` says or as the engine
/// does untold; the blocks some voice rested through; and how many
/// instances rested at seven seconds, a second after the last note.
fn render(piece: &Invention, resting: Option<bool>) -> (Vec<f32>, usize, usize) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    if let Some(resting) = resting {
        engine.set_resting(resting);
    }
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested, mut after) = (Vec::new(), 0, 0);
    let mut block = [0.0f32; BLOCK * 2];
    for b in 0..8 * RATE as usize / BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested += usize::from(engine.resting_instances() > 0);
        if b == 7 * RATE as usize / BLOCK {
            after = engine.resting_instances();
        }
    }
    (out, rested, after)
}

/// `voice` sounds above `floor`, never rests, and renders the same
/// resting on and off.
fn stays_awake(name: &str, voice: Value, floor: f32) {
    let piece = piece(voice);
    let (off, ..) = render(&piece, Some(false));
    let (on, rested, _) = render(&piece, Some(true));
    assert!(off.iter().any(|&x| x.abs() > floor), "{name} sounds");
    assert_eq!(rested, 0, "{name} keeps its voice awake");
    assert!(on == off, "{name} differs resting");
}

#[test]
fn random_sources_keep_their_voice_awake() {
    let noise = json!({ "id": "src", "type": "noise", "config": { "seed": 7 } });
    stays_awake(
        "noise",
        voice(vec![noise], &[("src.white", "vca.audio")]),
        0.01,
    );
    let granular = json!({ "id": "src", "type": "granular", "config": { "seed": 7 } });
    let grains = voice(
        vec![granular],
        &[
            ("osc.audio", "src.audio_left"),
            ("sus.gate", "src.trigger"),
            ("src.audio_left", "vca.audio"),
        ],
    );
    stays_awake("granular", grains, 0.001);
    let chance = json!({ "id": "src", "type": "chance", "config": { "seed": 7 } });
    stays_awake(
        "chance",
        pitched_by(chance, "src.clock", "frequency_1"),
        0.01,
    );
    let melody = json!({ "id": "src", "type": "melody", "config": { "seed": 7 } });
    stays_awake("melody", pitched_by(melody, "src.gate", "frequency"), 0.01);
}

#[test]
fn modules_that_keep_time_keep_their_voice_awake() {
    let clock = json!({ "id": "src", "type": "clock", "config": { "bpm": 120 } });
    let chopped = voice(
        vec![clock, json!({ "id": "chop", "type": "vca" })],
        &[
            ("osc.audio", "chop.audio"),
            ("src.beat_x4", "chop.level"),
            ("chop.audio", "vca.audio"),
        ],
    );
    stays_awake("clock", chopped, 0.01);
    let notes = json!([{ "note": 0 }, { "note": 4 }, { "note": 7 }, { "note": 12 }]);
    let steps = json!({ "id": "src", "type": "step_sequencer", "config": {
        "root_note": 60, "step_count": 4, "gate_length": 0.5, "pattern": notes } });
    stays_awake(
        "step_sequencer",
        pitched_by(steps, "src.clock", "frequency"),
        0.01,
    );
    let cells = json!({ "id": "src", "type": "cell_sequencer", "config": {
        "root_note": 60, "step_count": 4, "cells": [notes] } });
    stays_awake(
        "cell_sequencer",
        pitched_by(cells, "src.clock", "frequency"),
        0.01,
    );
    let drums = json!({ "id": "src", "type": "drum_map" });
    stays_awake(
        "drum_map",
        beside(vec![drums], &[("sus.gate", "src.clock")]),
        0.01,
    );
}

#[test]
fn modules_that_make_events_keep_their_voice_awake() {
    let scheduler = json!({ "id": "src", "type": "control_scheduler", "config": {
        "schedule": [
            { "at_step": 1, "module": "env", "control": "release", "value": 0.2 },
            { "at_step": 2, "module": "env", "control": "release", "value": 0.1 }
        ] } });
    let scheduled = beside(vec![scheduler], &[("sus.gate", "src.clock")]);
    stays_awake("control_scheduler", scheduled, 0.01);
    let agent = json!({ "id": "src", "type": "agent", "config": {
        "backend": "test:response", "prompt": "Describe the note.",
        "test_response": { "kind": "note", "summary": "ok", "payload": {},
            "confidence": 1.0, "warnings": [] } } });
    stays_awake(
        "agent",
        beside(vec![agent], &[("sus.gate", "src.trigger")]),
        0.01,
    );
    let code = json!({ "id": "src", "type": "code", "config": { "script": "function tick() {}" } });
    stays_awake("code", beside(vec![code], &[]), 0.01);
}

/// A 0.2 s decaying tone, written once for the test process.
fn tone() -> &'static str {
    static PATH: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = PATH.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for n in 0..RATE as usize / 5 {
            let t = n as f32 / RATE as f32;
            let value = (t * 330.0 * std::f32::consts::TAU).sin() * (-t * 15.0).exp();
            writer.write_sample(value * 0.5).unwrap();
        }
        writer.finalize().unwrap();
        (dir, path)
    });
    path.to_str().unwrap()
}

#[test]
fn an_engine_never_told_rests_sample_and_oscillator_voices() {
    let player = json!({ "id": "src", "type": "sample_player", "config": { "asset": tone() } });
    let sampled = voice(
        vec![player],
        &[("sus.gate", "src.play"), ("src.audio_left", "vca.audio")],
    );
    let sine = beside(vec![], &[]);
    for (name, voice) in [("sample", sampled), ("oscillator", sine)] {
        let piece = piece(voice);
        let (untold, rested, after) = render(&piece, None);
        let (off, ..) = render(&piece, Some(false));
        assert!(
            off.iter().any(|&x| x.abs() > 0.01),
            "the {name} voice sounds"
        );
        assert!(rested > 0, "the {name} voice rests by default");
        // A second after the last note, every voice that played rests
        // again: the four, and the instance holding them.
        assert_eq!(after, 5, "every {name} voice rests after the last note");
        assert!(untold == off, "the {name} voice differs resting");
    }
}

#[test]
fn a_type_that_says_nothing_about_resting_keeps_its_voice_awake() {
    for kind in ["resonator", "delay"] {
        let module = json!({ "id": "src", "type": kind });
        let ringing = voice(
            vec![module],
            &[("osc.audio", "src.audio"), ("src.audio", "vca.audio")],
        );
        stays_awake(kind, ringing, 0.001);
    }
}

/// Bounds as a resting voice gives them to a module fed only silence.
struct Silent;

impl InputBounds for Silent {
    fn bounds(&self, _port: usize) -> Option<(f32, f32)> {
        Some((0.0, 0.0))
    }
}

/// Each says of itself that skipping it would change what is heard, built
/// and run idle for a second, whatever its inputs are known to carry or
/// not: what keeps its voice awake is its own
/// answer, not another rule that happens to hold today (a module writing
/// controls, or an unproven pitch, also keeps a voice awake).
#[test]
fn each_says_it_cannot_be_skipped() {
    let registry = ModuleRegistry::default();
    let schedule = json!({ "schedule": [
        { "at_step": 1, "module": "env", "control": "release", "value": 0.2 }] });
    let agent = json!({ "backend": "test:response", "prompt": "Describe the note.",
        "test_response": { "kind": "note", "summary": "ok", "payload": {},
            "confidence": 1.0, "warnings": [] } });
    let seeded = json!({ "seed": 7 });
    let types = [
        ("noise", seeded.clone()),
        ("granular", seeded.clone()),
        ("chance", seeded.clone()),
        ("melody", seeded),
        ("clock", json!({})),
        ("step_sequencer", json!({})),
        ("cell_sequencer", json!({})),
        ("drum_map", json!({})),
        ("control_scheduler", schedule),
        ("agent", agent),
        ("code", json!({ "script": "function tick() {}" })),
        ("drive", json!({})),
        ("limiter", json!({})),
        ("contour", json!({ "mode": "ad" })),
        ("macro_oscillator", json!({})),
        ("resonator", json!({})),
        ("delay", json!({})),
    ];
    for (kind, config) in types {
        let mut built = registry.build(kind, RATE, &config).unwrap();
        let module = built.module.module_mut();
        for _ in 0..RATE as usize / BLOCK {
            module.process(BLOCK);
        }
        assert_eq!(module.skip(&Unbounded), Skip::Never, "{kind}");
        assert_eq!(
            module.skip(&Silent),
            Skip::Never,
            "{kind}, its inputs silent"
        );
    }
}
