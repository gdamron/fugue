//! A development instance rests while nothing it plays can be heard, and
//! plays, resting or not, exactly as it would have: test-only module types
//! (see `crate::test_support::rester`) say what resting asks of them.

use serde_json::{json, Value};

use crate::test_support::rester::ResterFactory;
use crate::{Invention, ModuleRegistry, RenderEngine};

pub(super) const RATE: u32 = 48_000;
pub(super) const BLOCK: usize = 128;

/// A voice: `modules` inside, its `gate` input into module `g`'s `in`, its
/// output from `out`, and a `rate` control on `count` when it has one.
pub(super) fn voice(modules: Value, connections: Value, gate: Option<&str>) -> Value {
    let inputs = match gate {
        Some(to) => json!([{ "name": "gate", "to": to, "to_port": "in" }]),
        None => json!([]),
    };
    let has_count = modules
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "count");
    let controls = match has_count {
        true => json!([{ "name": "rate", "module": "count", "control": "rate" }]),
        false => json!([]),
    };
    json!({ "version": "1.0.0", "modules": modules, "connections": connections,
            "inputs": inputs, "outputs": [{ "name": "out", "from": "out", "from_port": "out" }],
            "controls": controls })
}

pub(super) fn rester(id: &str, kind: &str) -> Value {
    json!({ "id": id, "type": "rester", "config": { "kind": kind } })
}

/// A counted sawtooth into `times`, opened by the gate: `between` names a
/// kind of module put between the count and `times` (none, `smooth` or
/// `plain`).
fn gated_count(between: Option<&str>) -> Value {
    let mut modules = vec![
        rester("count", "count"),
        rester("g", "gate"),
        rester("out", "times"),
    ];
    let mut connections =
        vec![json!({ "from": "g", "from_port": "out", "to": "out", "to_port": "b" })];
    let into_times = match between {
        Some(kind) => {
            modules.push(rester("mid", kind));
            connections
                .push(json!({ "from": "count", "from_port": "out", "to": "mid", "to_port": "in" }));
            "mid"
        }
        None => "count",
    };
    connections
        .push(json!({ "from": into_times, "from_port": "out", "to": "out", "to_port": "a" }));
    voice(json!(modules), json!(connections), Some("g"))
}

/// `voice` as instance `v`, its gate from a sequencer playing a note on
/// one step in eight (32nd notes at 120 bpm), its output to the dac.
pub(super) fn piece(voice: Value, extra: Value) -> Invention {
    let mut modules = vec![
        json!({ "id": "clock", "type": "clock", "config": { "bpm": 120 } }),
        json!({ "id": "seq", "type": "step_sequencer", "config": {
            "step_count": 8, "gate_length": 0.5,
            "pattern": [{"note": 0}, {"note": null}, {"note": null}, {"note": null},
                        {"note": null}, {"note": null}, {"note": null}, {"note": null}] } }),
        json!({ "id": "v", "type": "voice" }),
        json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } }),
    ];
    modules.extend(extra.as_array().cloned().unwrap_or_default());
    let mut connections = vec![
        json!({ "from": "clock", "from_port": "beat_x8", "to": "seq", "to_port": "clock" }),
        json!({ "from": "v", "from_port": "out", "to": "dac", "to_port": "audio_left" }),
    ];
    if voice["inputs"]
        .as_array()
        .is_some_and(|inputs| !inputs.is_empty())
    {
        connections
            .push(json!({ "from": "seq", "from_port": "gate", "to": "v", "to_port": "gate" }));
    }
    serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "voice", "definition": voice }],
        "modules": modules, "connections": connections
    }))
    .unwrap()
}

/// What `piece` plays over `blocks` blocks, resting or not, and how many
/// of those blocks the voice rested through.
pub(super) fn render(piece: &Invention, resting: bool, blocks: usize) -> (Vec<f32>, usize) {
    let mut engine = engine(piece, resting);
    let (mut out, mut rested) = (Vec::new(), 0);
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..blocks {
        engine.render_interleaved(&mut block).unwrap();
        out.extend(block.iter().step_by(2));
        rested += engine.resting_instances();
    }
    (out, rested)
}

/// An engine playing `piece`, resting or not, test modules registered.
pub(super) fn engine(piece: &Invention, resting: bool) -> RenderEngine {
    let mut registry = ModuleRegistry::default();
    registry.register(ResterFactory);
    let mut engine = RenderEngine::new(RATE);
    engine.set_resting(resting);
    engine.load_with(piece.clone(), registry).unwrap();
    engine.set_block_size(BLOCK);
    engine
}

#[test]
fn a_silent_voice_rests_and_plays_as_if_it_never_had() {
    let piece = piece(gated_count(None), json!([]));
    let (off, rested_off) = render(&piece, false, 2_000);
    let (on, rested) = render(&piece, true, 2_000);
    assert_eq!(rested_off, 0);
    assert!(rested > 1_000, "rested through {rested} blocks of 2000");
    assert!(off.iter().any(|&x| x != 0.0), "the voice plays");
    assert_eq!(on, off, "the voice plays the same resting");
}

#[test]
fn a_module_that_says_nothing_keeps_its_voice_awake() {
    let piece = piece(gated_count(Some("plain")), json!([]));
    let (off, _) = render(&piece, false, 1_000);
    let (on, rested) = render(&piece, true, 1_000);
    assert_eq!(rested, 0);
    assert_eq!(on, off);
}

/// A count at rate 0 inside a voice with no inputs: silent, so it rests,
/// until a scheduler writes its `rate` on step `step` of a fast clock.
fn written_awake(step: u32) -> Invention {
    let silent = voice(
        json!([{ "id": "count", "type": "rester", "config": { "kind": "count", "rate": 0.0 } },
               rester("out", "gate")]),
        json!([{ "from": "count", "from_port": "out", "to": "out", "to_port": "in" }]),
        None,
    );
    let scheduler = json!([{ "id": "sched", "type": "control_scheduler", "config": {
        "schedule": [{ "at_step": step, "module": "v", "control": "rate", "value": 0.5 }] } }]);
    let mut piece = piece(silent, scheduler);
    piece.connections.push(
        serde_json::from_value(
            json!({ "from": "clock", "from_port": "beat_x8", "to": "sched", "to_port": "clock" }),
        )
        .unwrap(),
    );
    piece
}

#[test]
fn an_automation_write_wakes_a_resting_voice_on_its_frame() {
    let piece = written_awake(5);
    let (off, _) = render(&piece, false, 400);
    let (on, rested) = render(&piece, true, 400);
    assert!(rested > 0, "the voice rested before the write");
    let first = off
        .iter()
        .position(|&x| x != 0.0)
        .expect("the write is heard");
    assert!(first > BLOCK, "the write lands after the voice could rest");
    assert_eq!(on, off, "the write is heard from the same frame resting");
}

#[test]
fn nothing_rests_with_resting_off() {
    let piece = piece(gated_count(None), json!([]));
    let (_, rested) = render(&piece, false, 500);
    assert_eq!(rested, 0);
}
