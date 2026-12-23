//! A sequencer's settings given through a development: what plays, and what
//! the load says of a value the sequencer cannot use, once.

use serde_json::{json, Value};

use crate::{ControlValue, RenderEngine};

/// What a `module_type` development's `control` holds once loaded with
/// `value`, and the load's warnings. The development is nested in `depth`
/// others, each passing the value down.
fn loaded(
    module_type: &str,
    control: &str,
    value: Value,
    depth: usize,
) -> (ControlValue, Vec<String>) {
    let exposing = |module_type: &str| {
        json!({
            "version": "1.0.0",
            "modules": [{ "id": "inner", "type": module_type }],
            "connections": [],
            "outputs": [{ "name": "gate", "from": "inner", "from_port": "gate" }],
            "controls": [{ "name": control, "module": "inner", "control": control }]
        })
    };
    let mut definition = exposing(module_type);
    for _ in 0..depth {
        let mut outer = exposing("part");
        outer["developments"] = json!([{ "name": "part", "definition": definition }]);
        definition = outer;
    }
    let invention = json!({
        "version": "1.0.0",
        "developments": [{ "name": "part", "definition": definition }],
        "modules": [{ "id": "p", "type": "part", "config": { control: value } }],
        "connections": []
    });
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&invention.to_string()).unwrap();
    let held = engine.get_control("p", control).unwrap();
    (held, engine.load_warnings())
}

#[test]
fn a_switch_as_text_is_taken_and_a_number_is_reported_once() {
    for depth in [0, 1] {
        let load = |value| loaded("cell_sequencer", "wait_for_cycle_end", value, depth);
        assert_eq!(load(json!("true")), (ControlValue::Bool(true), Vec::new()));
        let (held, warnings) = load(json!(1));
        assert_eq!(held, ControlValue::Bool(false));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("starts where its definition starts it"));
    }
}

#[test]
fn a_mode_as_a_number_is_reported_once() {
    for module_type in ["step_sequencer", "cell_sequencer"] {
        for depth in [0, 1] {
            let (held, warnings) = loaded(module_type, "mode", json!(1), depth);
            assert_eq!(held, "loop".into());
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains("starts where its definition starts it"));
        }
    }
}

#[test]
fn a_long_pattern_plays_its_first_steps_and_says_only_that() {
    let steps: Vec<i32> = (0..70).collect();
    for depth in [0, 1] {
        let text = json!(json!(steps).to_string());
        let (held, warnings) = loaded("step_sequencer", "pattern", text, depth);
        let held: Vec<Value> = serde_json::from_str(held.as_string().unwrap()).unwrap();
        let notes: Vec<_> = held.iter().map(|step| step["note"].as_i64()).collect();
        assert_eq!(notes, (0..64).map(Some).collect::<Vec<_>>());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("only the first 64"), "{warnings:?}");
    }
}
