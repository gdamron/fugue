//! An engine's basics: rendering, resetting, building a piece by hand, and
//! what its control writes take.

use super::end_gate_tests::ONE_SHOT_INVENTION;
use super::test_support::{first_difference, loaded, render_frames};
use super::RenderEngine;
use crate::module_config::tests::registry::base_config;
use crate::test_support::signal::peak;
use crate::{ControlValue, Invention};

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
fn a_render_with_nothing_loaded_or_half_a_frame_is_refused() {
    let mut engine = RenderEngine::new(48_000);
    let error = engine.render_interleaved(&mut [0.0; 4]).unwrap_err();
    assert_eq!(error.to_string(), "no invention loaded");
    engine.load_json(SIMPLE_INVENTION).unwrap();
    let error = engine.render_interleaved(&mut [0.0; 3]).unwrap_err();
    assert_eq!(error.to_string(), "output buffer length must be even");
    assert_eq!(engine.render_interleaved(&mut [0.0; 4]).unwrap(), 2);
}

/// A reset starts the piece over with its own values: it plays what a fresh
/// load plays.
#[test]
fn a_reset_plays_as_a_fresh_load() {
    let (mut engine, mut fresh) = (loaded(SIMPLE_INVENTION), loaded(SIMPLE_INVENTION));
    let level = ControlValue::Number(0.2);
    engine.perform_control("vca", "level", level).unwrap();
    render_frames(&mut engine, 1000);
    engine.reset().unwrap();
    let level = engine.get_control("vca", "level").unwrap();
    assert_eq!(level, ControlValue::Number(1.0));
    let played = [&mut engine, &mut fresh].map(|engine| render_frames(engine, 1000));
    assert_eq!(first_difference(&played[0], &played[1]), None);
}

/// Only the document's own list can make a cable twice, which plays it at
/// twice its level, as it always has.
#[test]
fn a_cable_that_is_there_is_refused_unless_the_document_lists_it_twice() {
    let mut engine = loaded(SIMPLE_INVENTION);
    let error = engine.connect("osc", "audio", "vca", "audio").unwrap_err();
    let said = "osc.audio is already connected to vca.audio";
    assert_eq!(error.to_string(), said);
    let once = render_frames(&mut engine, 1000);
    let mut untouched = loaded(SIMPLE_INVENTION);
    let expected = render_frames(&mut untouched, 1000);
    assert_eq!(first_difference(&once, &expected), None);

    // Listed twice, whether it comes with a load or with a reload.
    let mut document: Invention = serde_json::from_str(SIMPLE_INVENTION).unwrap();
    document.modules[1].config = serde_json::json!({ "level": 0.25 });
    let cable = document.connections.remove(0);
    let mut unpatched = loaded(&document.to_json().unwrap());
    document.connections.extend([cable.clone(), cable]);
    let mut listed = loaded(&document.to_json().unwrap());
    let doubled = peak(&render_frames(&mut listed, 1000));
    assert!(
        (doubled - 2.0 * 0.25 * peak(&expected)).abs() < 1e-3,
        "{doubled}"
    );
    unpatched.reload(document).unwrap();
    assert_eq!(unpatched.list_connections().len(), 3);
}

#[test]
fn a_retire_threshold_that_is_not_a_positive_number_is_ignored() {
    let mut engine = RenderEngine::new(48_000);
    engine.set_retire_threshold(72.0);
    for refused in [0.0, -60.0, f32::NAN, f32::INFINITY] {
        engine.set_retire_threshold(refused);
        assert_eq!(engine.retire_threshold(), 72.0, "{refused}");
    }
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
fn a_piece_built_by_edits_plays_as_the_same_piece_loaded() {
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

    // It plays as the piece loaded with the same modules and level plays.
    let mut whole = loaded(SIMPLE_INVENTION);
    let level = ControlValue::Number(0.5);
    whole.perform_control("vca", "level", level).unwrap();
    let played = [&mut engine, &mut whole].map(|engine| render_frames(engine, 1000));
    assert_eq!(first_difference(&played[0], &played[1]), None);
    assert!(played[0].iter().any(|sample| sample.abs() > 0.1));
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

/// A write the module refuses as it is made says why in words: a note past
/// the ones there are, and a module no longer there to take it.
#[test]
fn a_write_its_module_refuses_says_why() {
    let refusal = |engine: &RenderEngine, (module, key), value| {
        let write = engine.perform_control(module, key, ControlValue::Number(value));
        write.unwrap_err().to_string()
    };
    let engine = loaded(SIMPLE_INVENTION);
    let zones = base_config("sample_instrument");
    engine
        .add_module("inst", "sample_instrument", &zones)
        .unwrap();
    assert_eq!(
        refusal(&engine, ("inst", "note_on"), 200.0),
        "control error: Control 'note_on' cannot hold that value"
    );

    // Gone from the graph alone: an edit retires its surface too.
    let graph = engine.graph.clone().unwrap();
    graph.lock().unwrap().modules.shift_remove("vca");
    assert_eq!(
        refusal(&engine, ("vca", "level"), 0.5),
        "control error: Control 'level' was not applied: \
         its module was removed or rebuilt before it applied"
    );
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
