//! A development exposing an inner payload control: the payload is handed
//! on whole to its one alias, and the key reads back as last written.

use serde_json::json;

use super::*;
use crate::invention::graph::SignalGraph;
use crate::test_support::development::{self, ALONE};
use crate::test_support::host_dial::HostDialFactory;
use crate::test_support::tape::TapeFactory;

fn factory(controls: serde_json::Value) -> DevelopmentFactory {
    let mut registry = ModuleRegistry::default();
    registry.register(TapeFactory);
    registry.register(HostDialFactory);
    let definition = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "a", "type": "tape", "config": { "notes": [1] } },
            { "id": "b", "type": "tape" },
            { "id": "l", "type": "host_dial" }
        ],
        "connections": [],
        "outputs": [{ "name": "a", "from": "a", "from_port": "out" }],
        "controls": controls
    });
    development::factory("reel", definition, registry)
}

/// The development exposing `a`'s notes, built with `config`, running
/// alone in an offline graph.
fn running(config: serde_json::Value) -> (Arc<Mutex<SignalGraph>>, ControlSurfaceInstance) {
    let controls = json!([{ "name": "notes", "module": "a", "control": "notes" }]);
    development::running(factory(controls), config)
}

fn output(graph: &Arc<Mutex<SignalGraph>>) -> f32 {
    let mut graph = graph.lock().unwrap();
    let module = graph.modules[ALONE].module_mut();
    module.process(1);
    module.output_block(0)[0]
}

#[test]
fn a_development_reads_its_payload_back_as_its_alias_was_built() {
    let (graph, surface) = running(json!({}));
    assert_eq!(surface.get_control("notes").unwrap(), "[1.0]".into());
    assert_eq!(surface.controls()[0].default, "[1.0]".into());
    assert_eq!(output(&graph), 1.0);
}

#[test]
fn a_development_hands_its_payload_to_its_one_alias() {
    let (graph, surface) = running(json!({ "notes": "[2, 3]" }));
    assert_eq!(output(&graph), 5.0, "from its config");
    surface.set_control("notes", "[4]".into()).unwrap();
    assert_eq!(output(&graph), 4.0, "at once, offline");
    assert_eq!(surface.get_control("notes").unwrap(), "[4.0]".into());
    assert_eq!(surface.controls()[0].default, "[4.0]".into(), "listed too");
    assert!(surface.set_control("notes", "nope".into()).is_err());
    assert_eq!(surface.get_control("notes").unwrap(), "[4.0]".into());
}

#[test]
fn a_payload_key_reaching_two_controls_is_refused() {
    let both = json!([
        { "name": "notes", "module": "a", "control": "notes" },
        { "name": "notes", "module": "b", "control": "notes" }
    ]);
    // An undeclared alias (a host dial's waveform) may not share it either.
    let host = json!([
        { "name": "notes", "module": "l", "control": "waveform" },
        { "name": "notes", "module": "a", "control": "notes" }
    ]);
    let one = "Development control 'notes': a payload control reaches exactly one inner control";
    let and = format!("{one}, and 'notes' already reaches 'a.notes'");
    for (controls, said) in [(both, and.as_str()), (host, one)] {
        let error = factory(controls).build(48_000, &json!({})).err().unwrap();
        assert_eq!(error.to_string(), said);
    }
}

#[test]
fn a_developments_config_writes_a_payload_before_the_scalars_beside_it() {
    // The scalar's key sorts before the payload's, which carries a gain.
    let controls = json!([
        { "name": "a_gain", "module": "a", "control": "gain" },
        { "name": "notes", "module": "a", "control": "notes" }
    ]);
    let config = json!({ "a_gain": 0.5, "notes": r#"{"notes": [2], "gain": 0.25}"# });
    let (graph, _) = development::running(factory(controls), config);
    assert_eq!(
        output(&graph),
        1.0,
        "two notes at the gain written beside them"
    );
}

#[test]
fn a_development_has_an_asset_built_by_its_aliass_own_surface() {
    use crate::test_support::sampler::{wav, SamplerFactory};
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (wav(dir.path(), "a.wav", 441), wav(dir.path(), "b.wav", 882));
    let mut registry = ModuleRegistry::default();
    registry.register(SamplerFactory);
    let definition = json!({
        "version": "1.0.0",
        "modules": [{ "id": "s", "type": "sampler", "config": { "samples": [a, a] } }],
        "connections": [],
        "outputs": [{ "name": "frames", "from": "s", "from_port": "slot.1" }],
        "controls": [{ "name": "sample", "module": "s", "control": "asset.1" }]
    });
    let factory = development::factory("pad", definition, registry);
    // Written from its config while building, then live offline: each time
    // loaded with the sampler's own rate, which the development lacks.
    let mut built = factory.build(48_000, &json!({ "sample": b })).unwrap();
    let surface = built.control_surface.take().unwrap();
    let module = built.module.module_mut();
    surface.bind(crate::invention::declared::Route::Inner, module);
    module.process(1);
    assert_eq!(module.output_block(0)[0], 960.0);
    assert_eq!(surface.get_control("sample").unwrap(), b.as_str().into());
    let error = surface
        .set_control("sample", "nope.wav".into())
        .unwrap_err();
    assert!(error.contains("nope.wav"), "{error}");
    assert_eq!(surface.get_control("sample").unwrap(), b.as_str().into());
}
