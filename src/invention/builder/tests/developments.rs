use super::*;

#[test]
fn builds_inline_development_as_module() {
    let runtime = build(playing(voice()));

    let module = runtime.modules.get("lead").unwrap().module();
    assert!(module.inputs().contains(&"frequency"));
    assert!(module.outputs().contains(&"audio"));

    let controls = surface(&runtime, "lead").controls();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].key, "waveform");
}

#[test]
fn development_controls_alias_internal_surface() {
    let runtime = build(playing(voice()));
    let surface = surface(&runtime, "lead");
    let square = ControlValue::String("square".to_string());

    surface.set_control("waveform", square.clone()).unwrap();
    assert_eq!(surface.get_control("waveform").unwrap(), square);
}

#[test]
fn development_fans_out_exposed_inputs_and_caches_outputs() {
    let mut runtime = build(playing(json!({
        "modules": [
            { "id": "full", "type": "vca", "config": { "level": 1.0 } },
            { "id": "half", "type": "vca", "config": { "level": 0.5 } }
        ],
        "connections": [],
        "inputs": [
            { "name": "signal", "to": "full", "to_port": "audio" },
            { "name": "signal", "to": "half", "to_port": "audio" }
        ],
        "outputs": [
            { "name": "audio", "from": "full", "from_port": "audio" },
            { "name": "half", "from": "half", "from_port": "audio" }
        ]
    })));
    let lead = runtime.modules.get_mut("lead").unwrap().module_mut();

    lead.set_input("signal", 0.8).unwrap();
    lead.process(1);

    assert_eq!(lead.get_output("audio").unwrap(), 0.8);
    assert_eq!(lead.get_output("half").unwrap(), 0.4);
}

#[test]
fn a_development_giving_two_outputs_one_name_is_refused() {
    let mut definition = voice();
    let output = definition["outputs"][0].clone();
    definition["outputs"].as_array_mut().unwrap().push(output);
    let built = InventionBuilder::new(44_100).build(playing(definition));
    let error = built.err().expect("refused").to_string();
    assert!(error.contains("output 'audio' is given twice"), "{error}");
}

#[test]
fn resolves_relative_development_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("voice.json"), voice().to_string()).unwrap();
    let mut root = playing(voice());
    root.developments[0].definition = None;
    root.developments[0].path = Some("voice.json".to_string());
    root.source_path = Some(dir.path().join("root.json"));

    assert!(build(root).modules.contains_key("lead"));
}

/// A development may list the same control key several times to fan a write
/// out across internal modules: one `decay` reaching every voice of a bank.
#[test]
fn duplicate_development_control_keys_fan_out_writes() {
    let mut piece = playing(json!({
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "a", "type": "vca", "config": { "level": 0.5 } },
            { "id": "b", "type": "vca", "config": { "level": 0.5 } }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "a", "to_port": "audio" },
            { "from": "osc", "from_port": "audio", "to": "b", "to_port": "audio" }
        ],
        "outputs": [
            { "name": "audio", "from": "a", "from_port": "audio" },
            { "name": "other", "from": "b", "from_port": "audio" }
        ],
        "controls": [
            { "name": "level", "module": "a", "control": "level" },
            { "name": "level", "module": "b", "control": "level" }
        ]
    }));
    for output in ["audio", "other"] {
        piece.connections[0].from_port = Some(output.to_string());
        let mut engine = crate::RenderEngine::new(44_100);
        engine.load_invention(piece.clone()).unwrap();
        let listed = engine.list_controls(Some("lead")).unwrap();
        let levels = listed[0].1.iter().filter(|meta| meta.key == "level");
        assert_eq!(levels.count(), 1);

        let mut block = vec![0.0; 44_100];
        engine.render_interleaved(&mut block).unwrap();
        assert!(block.iter().any(|sample| *sample != 0.0), "{output}");
        engine.perform_control("lead", "level", 0.0.into()).unwrap();
        engine.render_interleaved(&mut block).unwrap();
        // The level glides to what was written.
        let settled = &block[block.len() / 2..];
        assert!(settled.iter().all(|sample| *sample == 0.0), "{output}");
    }
}

/// Each instance's nested builder works on its own copy of the registry, so
/// the second must register the inner development again.
#[test]
fn multiple_instances_of_nested_developments_build() {
    let runtime = build(invention(json!({
        "developments": [{ "name": "outer_voice", "definition": {
            "developments": [{ "name": "inner_voice", "definition": voice() }],
            "modules": [{ "id": "voice", "type": "inner_voice" }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "voice", "from_port": "audio" }]
        } }],
        "modules": [{ "id": "a", "type": "outer_voice" }, { "id": "b", "type": "outer_voice" }],
        "connections": []
    })));
    assert!(runtime.modules.contains_key("a"));
    assert!(runtime.modules.contains_key("b"));
}

/// A nested development is built from the definition loaded with the
/// document, not read from disk again each time its parent builds: a live
/// edit, or a check of one, must not depend on files changed since load.
#[test]
fn nested_developments_build_from_the_definitions_loaded_with_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let inner_path = dir.path().join("inner.json");
    let inner = json!({
        "version": "1.0.0",
        "modules": [{"id": "osc", "type": "oscillator", "config": {"frequency": 440.0}}],
        "connections": [],
        "outputs": [{"name": "audio", "from": "osc", "from_port": "audio"}]
    });
    std::fs::write(&inner_path, inner.to_string()).unwrap();
    let root = invention(json!({
        "version": "1.0.0",
        "developments": [{
            "name": "outer_voice",
            "definition": {
                "version": "1.0.0",
                "developments": [{"name": "inner_voice", "path": inner_path}],
                "modules": [{"id": "voice", "type": "inner_voice"}],
                "connections": [],
                "outputs": [{"name": "audio", "from": "voice", "from_port": "audio"}]
            }
        }],
        "modules": [{"id": "a", "type": "outer_voice"}],
        "connections": []
    }));
    let (runtime, _) = InventionBuilder::new(44_100).build(root).unwrap();

    std::fs::remove_file(&inner_path).unwrap();
    for registry in [runtime.registry.clone(), runtime.registry.for_validation()] {
        let built = registry.build("outer_voice", 44_100, &serde_json::Value::Null);
        assert!(built.is_ok(), "{:?}", built.err().map(|e| e.to_string()));
    }
}

/// Two sibling developments may each declare a different nested development
/// under the same alias; each builds from its own declaration.
#[test]
fn sibling_developments_build_their_own_nested_declarations() {
    let voice = |output: &str, frequency: f64| {
        json!({
            "name": "voice",
            "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "osc", "type": "oscillator", "config": { "frequency": frequency } }],
                "connections": [],
                "outputs": [{ "name": output, "from": "osc", "from_port": "audio" }]
            }
        })
    };
    let wrapper = |output: &str, frequency: f64| {
        json!({
            "version": "1.0.0",
            "developments": [voice(output, frequency)],
            "modules": [{ "id": "v", "type": "voice" }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "v", "from_port": output }]
        })
    };
    let root = invention(json!({
        "version": "1.0.0",
        "developments": [
            { "name": "low", "definition": wrapper("low_out", 110.0) },
            { "name": "high", "definition": wrapper("high_out", 880.0) }
        ],
        "modules": [{ "id": "a", "type": "low" }, { "id": "b", "type": "high" }],
        "connections": []
    }));
    let (runtime, _) = InventionBuilder::new(44_100).build(root).unwrap();
    for (id, registry) in [
        ("low", runtime.registry.clone()),
        ("high", runtime.registry.clone()),
    ] {
        let built = registry.build(id, 44_100, &serde_json::Value::Null);
        assert!(
            built.is_ok(),
            "{id}: {:?}",
            built.err().map(|e| e.to_string())
        );
    }
}

/// A development whose alias an enclosing scope already registered keeps
/// the inherited factory, so its own declaration is never read: a missing
/// file there does not fail the load.
#[test]
fn a_shadowed_nested_declaration_is_never_read() {
    let root = invention(json!({
        "version": "1.0.0",
        "developments": [
            {
                "name": "tone",
                "definition": {
                    "version": "1.0.0",
                    "modules": [{ "id": "osc", "type": "oscillator" }],
                    "connections": [],
                    "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }]
                }
            },
            {
                "name": "wrapper",
                "definition": {
                    "version": "1.0.0",
                    "developments": [{ "name": "tone", "path": "/no/such/tone.json" }],
                    "modules": [{ "id": "t", "type": "tone" }],
                    "connections": [],
                    "outputs": [{ "name": "audio", "from": "t", "from_port": "audio" }]
                }
            }
        ],
        "modules": [{ "id": "w", "type": "wrapper" }],
        "connections": []
    }));
    let built = InventionBuilder::new(44_100).build(root);
    assert!(built.is_ok(), "{:?}", built.err().map(|e| e.to_string()));
}
