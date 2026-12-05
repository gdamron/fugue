//! A development's exposed control declares the value its definition starts
//! it at, as a module type declares its own: an instance's config moves the
//! value it holds, never its declared default.

use serde_json::{json, Value};

use super::probe::PROBED;
use crate::{ControlMeta, ControlValue, RenderEngine};

/// An envelope development `pad` whose definition sets its ADSR's attack to
/// 0.3 and leaves its release out; `outer` holds a `pad` configured to an
/// attack of 0.4. `modules` are the piece's instances.
fn piece(modules: Value) -> Value {
    let exposed = json!([
        { "name": "attack", "module": "env", "control": "attack" },
        { "name": "release", "module": "env", "control": "release" }
    ]);
    json!({
        "version": "1.0.0",
        "developments": [
            { "name": "pad", "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "env", "type": "adsr", "config": { "attack": 0.3 } }],
                "connections": [],
                "outputs": [{ "name": "out", "from": "env", "from_port": "envelope" }],
                "controls": exposed
            } },
            { "name": "outer", "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "env", "type": "pad", "config": { "attack": 0.4 } }],
                "connections": [],
                "outputs": [{ "name": "out", "from": "env", "from_port": "out" }],
                "controls": exposed
            } }
        ],
        "modules": modules,
        "connections": []
    })
}

/// The piece loaded, with how many definitions it probed on this thread.
fn loaded(modules: Value) -> (RenderEngine, usize) {
    let before = PROBED.with(|count| count.get());
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece(modules).to_string()).unwrap();
    (engine, PROBED.with(|count| count.get()) - before)
}

/// `(value held, declared default given apart)` of `module`'s `key`.
fn listed(engine: &RenderEngine, module: &str, key: &str) -> (ControlValue, Option<ControlValue>) {
    let (_, metas) = engine.list_controls(Some(module)).unwrap().remove(0);
    let meta: ControlMeta = metas.into_iter().find(|meta| meta.key == key).unwrap();
    (meta.default, meta.declared_default)
}

fn number(value: f32) -> ControlValue {
    ControlValue::Number(value)
}

#[test]
fn an_instance_configuring_nothing_holds_its_declared_defaults_and_probes_nothing() {
    let (engine, probed) = loaded(json!([{ "id": "a", "type": "pad" }]));
    assert_eq!(probed, 0, "its controls start as its definition does");
    assert_eq!(listed(&engine, "a", "attack"), (number(0.3), None));
    assert_eq!(listed(&engine, "a", "release"), (number(0.2), None));
}

#[test]
fn a_configured_instance_declares_its_definitions_starts_found_once_per_type() {
    let (engine, probed) = loaded(json!([
        { "id": "a", "type": "pad", "config": { "attack": 0.5, "release": 0.9 } },
        { "id": "b", "type": "pad", "config": { "attack": 0.6 } }
    ]));
    assert_eq!(probed, 1, "one probe for the type");
    // The definition's attack, not the ADSR's own 0.01.
    assert_eq!(
        listed(&engine, "a", "attack"),
        (number(0.5), Some(number(0.3)))
    );
    // A control the definition leaves out declares its module's default.
    assert_eq!(
        listed(&engine, "a", "release"),
        (number(0.9), Some(number(0.2)))
    );
    assert_eq!(
        listed(&engine, "b", "attack"),
        (number(0.6), Some(number(0.3)))
    );
    assert_eq!(listed(&engine, "b", "release"), (number(0.2), None));
}

#[test]
fn a_nested_development_declares_what_its_outer_definition_starts_it_at() {
    let (engine, probed) = loaded(json!([
        { "id": "set", "type": "outer", "config": { "attack": 0.7, "release": 0.8 } },
        { "id": "plain", "type": "outer" }
    ]));
    assert_eq!(probed, 2, "one probe each for outer and the pad it holds");
    // The outer definition configures its pad's attack to 0.4; it leaves
    // the release to the pad, whose definition leaves it to the ADSR.
    assert_eq!(
        listed(&engine, "set", "attack"),
        (number(0.7), Some(number(0.4)))
    );
    assert_eq!(
        listed(&engine, "set", "release"),
        (number(0.8), Some(number(0.2)))
    );
    assert_eq!(listed(&engine, "plain", "attack"), (number(0.4), None));
}

#[test]
fn a_definition_start_outside_the_exposed_range_is_declared_within_it() {
    let piece = json!({
        "version": "1.0.0",
        "developments": [{ "name": "short", "definition": {
            "version": "1.0.0",
            "modules": [{ "id": "env", "type": "adsr", "config": { "attack": 0.3 } }],
            "connections": [],
            "outputs": [{ "name": "out", "from": "env", "from_port": "envelope" }],
            "controls": [{ "name": "attack", "module": "env", "control": "attack",
                           "range": { "min": 0.0, "max": 0.2 } }]
        } }],
        "modules": [
            { "id": "a", "type": "short", "config": { "attack": 0.1 } },
            { "id": "b", "type": "short" }
        ],
        "connections": []
    });
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece.to_string()).unwrap();
    // The definition starts it at 0.3, held to the range it exposes.
    assert_eq!(
        listed(&engine, "a", "attack"),
        (number(0.1), Some(number(0.2)))
    );
    assert_eq!(listed(&engine, "b", "attack"), (number(0.2), None));
}
