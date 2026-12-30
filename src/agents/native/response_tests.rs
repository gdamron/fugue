use serde_json::{json, Value};

use super::{apply_response, parse_json_response, validate_response};
use crate::modules::AgentControls;
use crate::{
    ControlSurface, ControlValue, Invention, InventionBuilder, NullBackend, RunningInvention,
};

#[test]
fn json_is_read_alone_or_from_the_prose_around_it() {
    let answer = json!({ "a": { "b": 1 } });
    assert_eq!(parse_json_response(r#"{"a":{"b":1}}"#), Ok(answer.clone()));
    let wrapped = "Here you go:\n```json\n{\"a\":{\"b\":1}}\n```\nEnjoy.";
    assert_eq!(parse_json_response(wrapped), Ok(answer));
    for text in ["", "no braces", "only {", "only }", "} backwards {"] {
        let error = parse_json_response(text).unwrap_err();
        assert_eq!(error, "response is not JSON", "{text}");
    }
    assert!(parse_json_response("{ not json }").is_err());
}

fn envelope(payload: Value) -> Value {
    json!({ "kind": "k", "summary": "s", "payload": payload, "confidence": 1.0, "warnings": [] })
}

#[test]
fn a_json_response_needs_every_envelope_key() {
    let config = json!({ "format": "json" });
    assert_eq!(validate_response(&config, &envelope(json!({}))), Ok(()));
    for key in ["kind", "summary", "payload", "confidence", "warnings"] {
        let mut response = envelope(json!({}));
        response.as_object_mut().unwrap().remove(key);
        let error = validate_response(&config, &response).unwrap_err();
        assert!(error.contains(&format!("'{key}'")), "{error}");
    }
    assert_eq!(
        validate_response(&json!({ "format": "raw_json" }), &json!([1])),
        Ok(())
    );
}

#[test]
fn a_step_pattern_is_checked_step_by_step() {
    let config = json!({ "format": "json", "schema_ref": "fugue.step_pattern.v1" });
    let check =
        |pattern: Value| validate_response(&config, &envelope(json!({ "pattern": pattern })));
    let step = json!({ "note": 3, "gate_length": 1.0 });
    assert_eq!(check(json!([step, { "note": null }])), Ok(()));
    assert_eq!(check(json!(vec![step.clone(); 64])), Ok(()));
    let spelled = json!([{ "note": -3.0, "gate_length": 1 }, { "note": 0, "gate_length": null }]);
    assert_eq!(check(spelled), Ok(()));
    for (pattern, expected) in [
        (json!("x"), "must be an array"),
        (json!([]), "1..=64"),
        (json!(vec![step; 65]), "1..=64"),
        (json!([3]), "must be an object"),
        (json!([{}]), "step.note"),
        (json!([{ "note": 1.5 }]), "step.note"),
        (json!([{ "note": 1, "gate_length": 1.1 }]), "gate_length"),
        (json!([{ "note": 1, "gate_length": "0.5" }]), "gate_length"),
    ] {
        let error = check(pattern).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    let missing = validate_response(&config, &envelope(json!({}))).unwrap_err();
    assert!(missing.contains("missing payload.pattern"), "{missing}");
}

/// A running piece of one oscillator, `osc`, at 220 Hz.
fn piece() -> RunningInvention {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220 } },
            { "id": "keys", "type": "note_player" },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    let piece = Invention::from_json(&document.to_string()).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(piece).unwrap();
    runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap()
}

/// Applies `response`, checking that the agent shows why it was refused.
fn apply(running: &RunningInvention, mappings: Value, response: Value) -> Result<(), String> {
    let config = json!({ "apply": mappings });
    let agent = AgentControls::new(true, "".into(), "".into(), "test:echo".into(), 0.0);
    let applied = apply_response(&agent, &config, &running.controller(), &response);
    let shown = applied.clone().err().unwrap_or_default();
    assert_eq!(agent.get_control("last_apply_error"), Ok(shown.into()));
    applied
}

#[test]
fn a_mapped_number_is_written_within_its_bounds() {
    let running = piece();
    let mapping = json!([{ "from": "$.payload.hz", "to": "osc", "control": "frequency",
                           "type": "number", "min": 100, "max": 400 }]);
    for (answered, written) in [
        (300.0, 300.0),
        (9_000.0, 400.0),
        (1.0, 100.0),
        (1e39, 400.0),
    ] {
        apply(
            &running,
            mapping.clone(),
            json!({ "payload": { "hz": answered } }),
        )
        .unwrap();
        assert_eq!(
            running.get_control("osc", "frequency").unwrap(),
            ControlValue::Number(written)
        );
    }
    running.stop();
}

#[test]
fn a_mapping_that_cannot_be_read_writes_nothing() {
    let running = piece();
    let good = json!({ "from": "hz", "to": "osc", "control": "frequency", "type": "number" });
    for (key, value, expected) in [
        ("from", Value::Null, "missing from"),
        ("to", Value::Null, "missing to"),
        ("control", Value::Null, "missing control"),
        ("from", json!("absent"), "'absent' not found"),
        ("from", json!("word"), "is not a number"),
        ("from", json!("huge"), "is too large a number"),
        ("type", json!("bool"), "is not a bool"),
        ("type", json!("tuple"), "unknown apply type 'tuple'"),
        ("to", json!("absent"), "absent"),
        (
            "control",
            json!("absent"),
            "unknown apply control 'osc:absent'",
        ),
        ("control", json!("waveform"), "waveform"),
    ] {
        let mut bad = good.clone();
        bad[key] = value;
        let response = json!({ "hz": 300, "word": "x", "huge": 1e39 });
        let error = apply(&running, json!([good, bad]), response).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(
            running.get_control("osc", "frequency").unwrap(),
            ControlValue::Number(220.0)
        );
    }
    running.stop();
}

#[test]
fn a_value_of_the_wrong_kind_for_its_control_writes_nothing() {
    let running = piece();
    let good = json!({ "from": "hz", "to": "osc", "control": "frequency", "type": "number" });
    let bad = json!({ "from": "word", "to": "osc", "control": "frequency" });
    let response = json!({ "hz": 300, "word": "x" });
    let error = apply(&running, json!([good, bad]), response).unwrap_err();
    assert!(error.contains("frequency"), "{error}");
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        ControlValue::Number(220.0)
    );
    running.stop();
}

#[test]
fn a_key_pressed_during_a_pause_is_dropped_and_the_rest_of_the_response_written() {
    let running = piece();
    running.pause();
    let mapping = json!([
        { "from": "press", "to": "keys", "control": "note_on" },
        { "from": "hz", "to": "osc", "control": "frequency", "type": "number" }
    ]);
    apply(&running, mapping, json!({ "press": "60 0.5", "hz": 300 })).unwrap();
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        ControlValue::Number(300.0)
    );
    running.stop();
}
