use super::*;
use crate::ControlValue;
use serde_json::{json, Value};

mod assets;
mod developments;

fn invention(document: Value) -> Invention {
    serde_json::from_value(document).unwrap()
}

fn build(invention: Invention) -> InventionRuntime {
    InventionBuilder::new(44_100).build(invention).unwrap().0
}

/// The control surface of module `id`.
fn surface(runtime: &InventionRuntime, id: &str) -> ControlSurfaceInstance {
    runtime.control_surfaces.lock().unwrap()[id].clone()
}

/// An oscillator through a VCA, its frequency an input and its waveform a
/// control.
fn voice() -> Value {
    json!({
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "vca", "type": "vca", "config": { "level": 1.0 } }
        ],
        "connections": [{ "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" }],
        "inputs": [{ "name": "frequency", "to": "osc", "to_port": "frequency" }],
        "outputs": [{ "name": "audio", "from": "vca", "from_port": "audio" }],
        "controls": [{ "name": "waveform", "module": "osc", "control": "waveform" }]
    })
}

/// A piece whose module `lead` is an instance of `definition`.
fn playing(definition: Value) -> Invention {
    invention(json!({
        "developments": [{ "name": "voice", "definition": definition }],
        "modules": [{ "id": "lead", "type": "voice" }, { "id": "dac", "type": "dac" }],
        "connections": [{ "from": "lead", "from_port": "audio", "to": "dac", "to_port": "audio" }]
    }))
}

#[test]
fn a_document_that_cannot_be_wired_is_refused_by_what_is_wrong() {
    let connecting = |connection: Value| {
        json!({
            "modules": [{ "id": "osc", "type": "oscillator" }, { "id": "dac", "type": "dac" }],
            "connections": [connection]
        })
    };
    let declaring = |names: [&str; 2]| {
        let developments = names.map(|name| json!({ "name": name, "definition": voice() }));
        json!({ "developments": developments, "modules": [], "connections": [] })
    };
    for (document, expected) in [
        (
            connecting(
                json!({ "from": "no", "from_port": "audio", "to": "dac", "to_port": "audio" }),
            ),
            "Unknown source module: no",
        ),
        (
            connecting(
                json!({ "from": "osc", "from_port": "audio", "to": "no", "to_port": "audio" }),
            ),
            "Unknown destination module: no",
        ),
        (
            connecting(json!({ "from": "osc", "to": "dac", "to_port": "audio" })),
            "Missing from_port in connection from osc",
        ),
        (
            connecting(json!({ "from": "osc", "from_port": "audio", "to": "dac" })),
            "Missing to_port in connection to dac",
        ),
        (
            connecting(
                json!({ "from": "osc", "from_port": "no", "to": "dac", "to_port": "audio" }),
            ),
            "does not have output port 'no'",
        ),
        (declaring(["pad", "pad"]), "duplicate_type_name"),
        (declaring(["pad", "oscillator"]), "duplicate_type_name"),
    ] {
        let built = InventionBuilder::new(44_100).build(invention(document));
        let error = built.err().expect(expected).to_string();
        assert!(error.contains(expected), "{error}");
    }
}
