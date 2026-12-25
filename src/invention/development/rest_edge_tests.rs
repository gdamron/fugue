//! The edges of resting: what reaches a resting instance between its
//! blocks, and what its warm-up must not replay wrongly. Each plays as if
//! the instance had never rested.

use serde_json::{json, Value};

use super::rest_tests::{biggest_difference, engine, piece, render, rester, voice, BLOCK};
use crate::{ControlValue, Invention};

/// What `piece` plays rendered in calls of `chunks` frames, resting or not.
fn render_chunks(piece: &Invention, resting: bool, chunks: &[usize]) -> Vec<f32> {
    let mut engine = engine(piece, resting);
    let mut out = Vec::new();
    for &frames in chunks {
        let mut block = vec![0.0f32; frames * 2];
        engine.render_interleaved(&mut block).unwrap();
        out.extend(block.iter().step_by(2));
    }
    out
}

fn connect(piece: &mut Invention, connection: Value) {
    piece
        .connections
        .push(serde_json::from_value(connection).unwrap());
}

/// A voice that rests after a one-frame silent block, following a full
/// block that played: the next full block it sleeps through is silent on
/// every frame, as it would be awake.
#[test]
fn a_short_silent_block_leaves_nothing_stale_behind() {
    let gate = piece(
        voice(json!([rester("out", "gate")]), json!([]), Some("out")),
        json!([]),
    );
    let (off, _) = render(&gate, false, 100);
    let falls = (1..off.len())
        .find(|&i| off[i - 1] != 0.0 && off[i] == 0.0)
        .unwrap();
    assert!(falls > BLOCK, "the gate falls after a whole block");
    let mut chunks = vec![falls - BLOCK, BLOCK, 1];
    chunks.extend([BLOCK; 20]);
    let off = render_chunks(&gate, false, &chunks);
    let on = render_chunks(&gate, true, &chunks);
    assert_eq!(on, off);
}

/// A voice whose oscillator's pitch is exposed, gated by its note.
fn pitched_voice() -> Value {
    json!({ "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440 } },
            rester("out", "times")
        ],
        "connections": [{ "from": "osc", "from_port": "audio", "to": "out", "to_port": "a" }],
        "inputs": [{ "name": "gate", "to": "out", "to_port": "b" }],
        "outputs": [{ "name": "out", "from": "out", "from_port": "out" }],
        "controls": [{ "name": "pitch", "module": "osc", "control": "frequency" }] })
}

/// A pitch written to a resting voice takes effect from the write: the
/// frames it slept through keep the pitch they had.
#[test]
fn a_write_to_a_resting_voice_changes_nothing_it_slept_through() {
    let piece = piece(pitched_voice(), json!([]));
    let mut played: Vec<Vec<f32>> = Vec::new();
    for resting in [false, true] {
        let mut engine = engine(&piece, resting);
        let mut out = Vec::new();
        let mut block = [0.0f32; BLOCK * 2];
        for b in 0..400 {
            if b == 300 {
                let pitch = ControlValue::Number(460.0);
                engine.perform_control("v", "pitch", pitch).unwrap();
            }
            engine.render_interleaved(&mut block).unwrap();
            out.extend(block.iter().step_by(2));
        }
        played.push(out);
    }
    assert!(played[0].iter().any(|&x| x != 0.0), "the voice plays");
    assert_eq!(played[1], played[0]);
}

/// A signal from outside a voice, smoothed inside it: while the voice
/// rests the signal steps, and the voice wakes for it rather than warming
/// up on the value it held.
#[test]
fn a_signal_that_steps_while_a_voice_rests_wakes_it() {
    let voice = json!({ "version": "1.0.0",
        "modules": [rester("s", "smooth"), rester("out", "times")],
        "connections": [{ "from": "s", "from_port": "out", "to": "out", "to_port": "a" }],
        "inputs": [{ "name": "gate", "to": "out", "to_port": "b" },
                   { "name": "sig", "to": "s", "to_port": "in" }],
        "outputs": [{ "name": "out", "from": "out", "from_port": "out" }] });
    let square = json!([{ "id": "lfo", "type": "lfo",
        "config": { "rate": 0.3, "waveform": "square" } }]);
    let mut piece = piece(voice, square);
    connect(
        &mut piece,
        json!({ "from": "lfo", "from_port": "bipolar", "to": "v", "to_port": "sig" }),
    );
    let (off, _) = render(&piece, false, 3_000);
    let (on, rested) = render(&piece, true, 3_000);
    assert!(rested > 1_000, "rested through {rested} blocks");
    let difference = biggest_difference(&on, &off);
    assert!(difference < 1.0e-6, "differs by {difference}");
}

/// A tempo-synced LFO whose tempo moves within the block it goes to rest
/// after moves on at the tempo that then holds.
#[test]
fn a_synced_lfo_moves_on_at_the_tempo_it_rested_at() {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "lfo", "type": "lfo",
              "config": { "waveform": "sine", "division": "quarter_note" } },
            rester("out", "times")
        ],
        "connections": [{ "from": "lfo", "from_port": "bipolar", "to": "out", "to_port": "a" }],
        "inputs": [{ "name": "gate", "to": "out", "to_port": "b" },
                   { "name": "bpm", "to": "lfo", "to_port": "bpm" }],
        "outputs": [{ "name": "out", "from": "out", "from_port": "out" }] });
    // A tempo that steps between notes, as a sequencer's pitch does.
    let tempo = json!([{ "id": "tempo", "type": "step_sequencer", "config": {
        "step_count": 8, "gate_length": 1.0, "root_note": 60,
        "pattern": [{"note": 0}, {"note": 0}, {"note": 0}, {"note": 0},
                    {"note": 7}, {"note": 7}, {"note": 7}, {"note": 7}] } }]);
    let mut piece = piece(voice, tempo);
    for connection in [
        json!({ "from": "clock", "from_port": "beat_x8", "to": "tempo", "to_port": "clock" }),
        json!({ "from": "tempo", "from_port": "frequency", "to": "v", "to_port": "bpm" }),
    ] {
        connect(&mut piece, connection);
    }
    let (off, _) = render(&piece, false, 2_000);
    let (on, rested) = render(&piece, true, 2_000);
    assert!(rested > 1_000, "rested through {rested} blocks");
    assert_eq!(on, off);
}

/// A voice holding another development whose count an automation write
/// starts, beside a module that settles: the write lands on its own frame,
/// never during the warm-up that replays frames already past.
#[test]
fn a_warm_up_leaves_a_nested_voices_automation_for_its_frame() {
    let counter = json!({ "version": "1.0.0",
        "modules": [{ "id": "count", "type": "rester", "config": { "kind": "count", "rate": 0.0 } }],
        "connections": [],
        "outputs": [{ "name": "out", "from": "count", "from_port": "out" }],
        "controls": [{ "name": "rate", "module": "count", "control": "rate" }] });
    let voice = json!({ "version": "1.0.0",
        "developments": [{ "name": "counter", "definition": counter }],
        "modules": [{ "id": "inner", "type": "counter" }, rester("s", "smooth"),
                    rester("out", "times")],
        "connections": [
            { "from": "inner", "from_port": "out", "to": "s", "to_port": "in" },
            { "from": "s", "from_port": "out", "to": "out", "to_port": "a" },
            { "from": "inner", "from_port": "out", "to": "out", "to_port": "b" }
        ],
        "outputs": [{ "name": "out", "from": "out", "from_port": "out" }],
        "controls": [{ "name": "rate", "module": "inner", "control": "rate" }] });
    let scheduler = json!([{ "id": "sched", "type": "control_scheduler", "config": {
        "schedule": [{ "at_step": 5, "module": "v", "control": "rate", "value": 0.5 }] } }]);
    let mut piece = piece(voice, scheduler);
    connect(
        &mut piece,
        json!({ "from": "clock", "from_port": "beat_x8", "to": "sched", "to_port": "clock" }),
    );
    let (off, _) = render(&piece, false, 400);
    let (on, rested) = render(&piece, true, 400);
    assert!(rested > 0, "the voice rested before the write");
    assert!(off.iter().any(|&x| x != 0.0), "the write is heard");
    assert_eq!(on, off);
}

/// A sawtooth through a lowpass at a quarter of the rate with no
/// resonance, whose poles sit at zero, into a gated vca: the filter still
/// holds two frames, and the voice wakes with them as they would be.
#[test]
fn a_filter_whose_poles_sit_at_zero_wakes_as_it_would_have_played() {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth", "frequency": 125 } },
            { "id": "lp", "type": "filter",
              "config": { "filter_type": "lowpass", "cutoff": 12000, "resonance": 0.0 } },
            { "id": "out", "type": "vca", "config": { "level": 1.0 } }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "lp", "to_port": "audio" },
            { "from": "lp", "from_port": "audio", "to": "out", "to_port": "audio" }
        ],
        "inputs": [{ "name": "gate", "to": "out", "to_port": "level" }],
        "outputs": [{ "name": "out", "from": "out", "from_port": "audio" }] });
    let piece = piece(voice, json!([]));
    // Blocks of 120 frames after one of 119: each note opens the vca on a
    // block's first frame, so nothing runs the filter before it is heard.
    let play = |resting: bool| {
        let mut engine = engine(&piece, resting);
        engine.set_block_size(120);
        let (mut out, mut rested) = (Vec::new(), 0);
        let mut block = vec![0.0f32; 238];
        for _ in 0..800 {
            engine.render_interleaved(&mut block).unwrap();
            out.extend(block.iter().step_by(2));
            block.resize(240, 0.0);
            rested += engine.resting_instances();
        }
        (out, rested)
    };
    let (off, _) = play(false);
    let (on, rested) = play(true);
    assert!(rested > 100, "rested through {rested} blocks");
    let difference = biggest_difference(&on, &off);
    assert!(difference < 1.0e-6, "differs by {difference}");
}

/// Smoothers one after another each settle after the one before has, up to
/// the longest warm-up a voice may owe: one more and it never rests.
#[test]
fn a_voice_whose_warm_up_would_run_too_long_stays_awake() {
    let smoothed = |count: usize| {
        let mut modules = vec![rester("g", "gate"), rester("count", "count")];
        let mut connections =
            vec![json!({ "from": "g", "from_port": "out", "to": "out", "to_port": "b" })];
        let mut last = "count".to_string();
        for n in 0..count {
            let id = format!("s{n}");
            modules.push(rester(&id, "smooth"));
            connections
                .push(json!({ "from": last, "from_port": "out", "to": id, "to_port": "in" }));
            last = id;
        }
        modules.push(rester("out", "times"));
        connections.push(json!({ "from": last, "from_port": "out", "to": "out", "to_port": "a" }));
        piece(
            voice(json!(modules), json!(connections), Some("g")),
            json!([]),
        )
    };
    let (_, rested) = render(&smoothed(4), true, 1_000);
    assert!(rested > 0, "2,048 frames is no more than it may owe");
    let (_, rested) = render(&smoothed(5), true, 1_000);
    assert_eq!(rested, 0);
}

/// A loop inside a voice carries its own sound around, so no silence at the
/// voice's output says it is over.
#[test]
fn a_voice_holding_a_loop_stays_awake() {
    let modules = json!([
        rester("g", "gate"),
        rester("back", "times"),
        rester("out", "times")
    ]);
    let mut connections = vec![
        json!({ "from": "g", "from_port": "out", "to": "back", "to_port": "a" }),
        json!({ "from": "back", "from_port": "out", "to": "out", "to_port": "a" }),
        json!({ "from": "g", "from_port": "out", "to": "out", "to_port": "b" }),
    ];
    let rested = |connections: &[Value]| {
        let voice = voice(modules.clone(), json!(connections), Some("g"));
        render(&piece(voice, json!([])), true, 1_000).1
    };
    assert!(rested(&connections) > 0, "without the loop it rests");
    connections.push(json!({ "from": "back", "from_port": "out", "to": "back", "to_port": "b" }));
    assert_eq!(rested(&connections), 0);
}

/// Voices added in two edits while an instance rests: those it had, and
/// those it gains, sound on the next notes as if all had been there from
/// the start.
#[test]
fn voices_added_while_an_instance_rests_play_as_if_always_there() {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 437 } },
            { "id": "out", "type": "vca", "config": { "level": 1.0 } }
        ],
        "connections": [{ "from": "osc", "from_port": "audio", "to": "out", "to_port": "audio" }],
        "inputs": [{ "name": "gate", "to": "out", "to_port": "level" }],
        "outputs": [{ "name": "out", "from": "out", "from_port": "audio" }] });
    let of = |voices: u32| {
        let mut piece = piece(voice.clone(), json!([]));
        let v = piece.modules.iter_mut().find(|m| m.id == "v").unwrap();
        v.config = json!({ "voice_count": voices });
        piece
    };
    // A note every 187 blocks, each on the next voice.
    let (whole, _) = render(&of(4), true, 800);
    let mut engine = engine(&of(2), true);
    let mut grown = Vec::new();
    let mut block = [0.0f32; BLOCK * 2];
    for b in 0..800 {
        if let Some(voices) = [(100, 3), (150, 4)].iter().find(|(at, _)| *at == b) {
            assert!(engine.resting_instances() > 0, "it rests at the edit");
            engine.reload(of(voices.1)).unwrap();
        }
        engine.render_interleaved(&mut block).unwrap();
        grown.extend(block.iter().step_by(2));
    }
    assert!(whole.iter().any(|&x| x.abs() > 0.1), "the voices play");
    let difference = biggest_difference(&grown, &whole);
    assert!(difference < 1.0e-6, "differs by {difference}");
}
