//! A batch's control write on a development instance whose rules are fixed
//! at build is checked on the running instance, building nothing: on an
//! offline render, which the browser player runs on its audio thread, for
//! an immediate and a planned batch alike. One whose rules a value can
//! change is still checked on a copy built as authored.

use serde_json::{json, Value};

use super::starting_values::ASSEMBLED;
use crate::rpc::StructuralEdit;
use crate::{ControlValue, RenderEngine};

const RATE: u32 = 48_000;

fn pad_voice() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap()
}

/// A voice whose `steps` names a melody's `degree_count`, a count that
/// sizes the melody's other controls: its rules change with its values.
fn counting_voice() -> Value {
    json!({
        "version": "1.0.0",
        "modules": [{ "id": "tune", "type": "melody" }],
        "connections": [],
        "outputs": [{ "name": "pitch", "from": "tune", "from_port": "frequency" }],
        "controls": [{ "name": "steps", "module": "tune", "control": "degree_count" }]
    })
}

/// A render playing `pad` (the pad voice, sixteen voices of it) and
/// `counter` (one counting voice).
fn engine() -> RenderEngine {
    let document = json!({
        "version": "1.0.0",
        "developments": [
            { "name": "pad_voice", "definition": pad_voice() },
            { "name": "counting", "definition": counting_voice() }
        ],
        "modules": [
            { "id": "pad", "type": "pad_voice", "config": { "voice_count": 16 } },
            { "id": "counter", "type": "counting" },
            { "id": "out", "type": "dac" }
        ],
        "connections": [
            { "from": "pad", "from_port": "audio", "to": "out", "to_port": "audio_left" }
        ]
    });
    let mut engine = RenderEngine::new(RATE);
    engine.load_json(&document.to_string()).unwrap();
    let mut block = vec![0.0; 256];
    engine.render_interleaved(&mut block).unwrap();
    engine
}

fn batch(edits: Value) -> Vec<StructuralEdit> {
    serde_json::from_value(edits).unwrap()
}

/// How many development definitions `apply` builds on this thread.
fn assembled(apply: impl FnOnce()) -> usize {
    let before = ASSEMBLED.with(|count| count.get());
    apply();
    ASSEMBLED.with(|count| count.get()) - before
}

#[test]
fn a_write_reaching_sixteen_voices_builds_none_of_them() {
    let engine = engine();
    let writes = batch(json!([
        { "op": "set_control", "module_id": "pad", "key": "warmth", "value": 600.0 },
        { "op": "set_control", "module_id": "pad", "key": "warmth", "value": 2400.0 },
        { "op": "set_control", "module_id": "pad", "key": "attack", "value": 0.2 }
    ]));
    let built = assembled(|| {
        engine.apply_edits(&writes).unwrap();
    });
    assert_eq!(built, 0, "the immediate batch built {built} definitions");
    let built = assembled(|| {
        engine.apply_edits_planned(&writes).unwrap();
    });
    assert_eq!(built, 0, "the planned batch built {built} definitions");
    assert_eq!(
        engine.get_control("pad", "warmth").unwrap(),
        ControlValue::Number(2400.0)
    );
}

#[test]
fn a_write_to_a_development_whose_rules_a_value_changes_is_checked_on_a_copy() {
    let engine = engine();
    let writes = batch(json!([
        { "op": "set_control", "module_id": "counter", "key": "steps", "value": 3 }
    ]));
    let built = assembled(|| {
        engine.apply_edits(&writes).unwrap();
    });
    assert_eq!(built, 1, "its copy, built as authored");
}
