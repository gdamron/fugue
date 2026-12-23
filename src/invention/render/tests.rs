use super::end_gate_tests::ONE_SHOT_INVENTION;
use super::RenderEngine;
use crate::ControlValue;

pub(super) const SIMPLE_INVENTION: &str = r#"{
    "version": "1.0.0",
    "title": "render-test",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
        { "id": "vca", "type": "vca", "config": {} },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
        { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

#[test]
fn render_engine_renders_interleaved_audio() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(SIMPLE_INVENTION).unwrap();
    engine
        .perform_control("vca", "level", ControlValue::Number(0.5))
        .unwrap();

    let mut output = [0.0f32; 16];
    let frames = engine.render_interleaved(&mut output).unwrap();

    assert_eq!(frames, 8);
    assert!(output.iter().any(|sample| sample.abs() > 0.0));
}

#[test]
fn render_engine_reset_restores_state() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(SIMPLE_INVENTION).unwrap();
    engine
        .perform_control("vca", "level", ControlValue::Number(0.0))
        .unwrap();

    let mut silent = [0.0f32; 8];
    engine.render_interleaved(&mut silent).unwrap();

    engine
        .perform_control("vca", "level", ControlValue::Number(0.8))
        .unwrap();
    engine.reset().unwrap();

    let level = engine.get_control("vca", "level").unwrap();
    assert_eq!(level, ControlValue::Number(1.0));
}

#[test]
fn reset_loads_the_last_invention_loaded_however_it_was_loaded() {
    let mut engine = RenderEngine::new(48_000);
    assert!(engine.reset().is_err(), "nothing is loaded");

    engine.load_json(SIMPLE_INVENTION).unwrap();
    let mut other = crate::Invention::from_json(SIMPLE_INVENTION).unwrap();
    other.modules[0].config["frequency"] = 220.0.into();
    engine.load_invention(other).unwrap();
    engine
        .perform_control("osc", "frequency", ControlValue::Number(330.0))
        .unwrap();
    engine.reset().unwrap();

    let frequency = engine.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(220.0));
}

#[test]
fn render_engine_supports_runtime_graph_mutation() {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "version": "1.0.0",
            "modules": [
                { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
            ],
            "connections": []
        }"#,
        )
        .unwrap();

    engine
        .add_module(
            "osc",
            "oscillator",
            &serde_json::json!({ "waveform": "sine", "frequency": 440.0 }),
        )
        .unwrap();
    engine
        .add_module("vca", "vca", &serde_json::json!({}))
        .unwrap();
    engine.connect("osc", "audio", "vca", "audio").unwrap();
    engine.connect("vca", "audio", "dac", "audio").unwrap();
    engine
        .perform_control("vca", "level", ControlValue::Number(0.5))
        .unwrap();

    assert_eq!(engine.list_modules().len(), 3);
    assert_eq!(engine.list_connections().len(), 2);

    let mut output = [0.0f32; 16];
    engine.render_interleaved(&mut output).unwrap();
    assert!(output.iter().any(|sample| sample.abs() > 0.0));
}

#[test]
fn render_engine_set_control_refuses_non_finite_numbers() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(SIMPLE_INVENTION).unwrap();

    for value in [
        ControlValue::Number(f32::NAN),
        ControlValue::String("1e39".to_string()),
    ] {
        let error = engine
            .perform_control("osc", "frequency", value.clone())
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("control 'osc.frequency' expects a finite number"),
            "{value:?}: {error}"
        );
        assert_eq!(
            engine.get_control("osc", "frequency").unwrap(),
            ControlValue::Number(440.0),
            "{value:?} left the module unchanged"
        );
    }
}

/// A pattern written to an offline render applies at once, even between
/// blocks: the render matches one built with the new pattern from the
/// step after the write.
#[test]
fn an_offline_pattern_write_applies_at_once() {
    let slow = ONE_SHOT_INVENTION.replace("22500.0", "11250.0");
    let (old, new) = (
        r#"[ { "note": 0 }, { "note": 2 }, { "note": 4 }, { "note": 5 } ]"#,
        r#"[{"note": 0}, {"note": 9}, {"note": 7}]"#,
    );
    let render = |document: &str, write: Option<&str>| {
        let mut engine = RenderEngine::new(48_000);
        engine.load_json(document).unwrap();
        // 37 frames: the write lands partway through a block.
        let mut first = vec![0.0f32; 74];
        engine.render_interleaved(&mut first).unwrap();
        if let Some(pattern) = write {
            engine
                .perform_control("seq", "pattern", pattern.into())
                .unwrap();
            assert_eq!(
                engine.get_control("seq", "pattern").unwrap(),
                r#"[{"note":0},{"note":9},{"note":7}]"#.into()
            );
        }
        let mut rest = vec![0.0f32; 4_096];
        engine.render_interleaved(&mut rest).unwrap();
        (first, rest)
    };
    let written = render(&slow, Some(new));
    assert_eq!(written, render(&slow.replace(old, new), None));
    assert_ne!(written, render(&slow, None));
}
