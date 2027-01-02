//! What an instance's config asks of its voices, and what is said of them.

use serde_json::json;

use super::declared_tests::factory;
use super::voices::{as_the_instance, requested};
use super::*;
use crate::modules::divisi::MAX_VOICES;

fn voice(controls: serde_json::Value) -> Invention {
    serde_json::from_value(json!({
        "version": "1.0.0",
        "modules": [{ "id": "osc", "type": "oscillator" }],
        "connections": [],
        "inputs": [{ "name": "frequency", "to": "osc", "to_port": "frequency" }],
        "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }],
        "controls": controls
    }))
    .unwrap()
}

#[test]
fn only_a_count_or_a_lone_reuse_pitch_asks_for_voices() {
    let plain = voice(json!([]));
    for config in [json!(null), json!({}), json!({ "frequency": 3 })] {
        assert!(requested("v", &plain, &config).unwrap().is_none());
    }
    assert!(requested("v", &plain, &json!({ "voice_count": 1 }))
        .unwrap()
        .is_some());
    // A whole number written as a float is the same count.
    assert!(requested("v", &plain, &json!({ "voice_count": 16.0 }))
        .unwrap()
        .is_some());
    let own = voice(json!([{ "name": "reuse_pitch", "module": "osc", "control": "frequency" }]));
    assert!(requested("v", &own, &json!({ "reuse_pitch": 2 }))
        .unwrap()
        .is_none());
    assert!(requested("v", &plain, &json!({ "reuse_pitch": true })).is_err());
}

/// Which note ends is told by its pitch, so voices that are given none take
/// the gate's word for it.
#[test]
fn voices_told_the_pitch_and_the_gate_take_which_note_ends() {
    let takes_note_off = |inputs: &[&str]| {
        let port = |name: &&str| json!({ "name": name, "to": "osc", "to_port": "frequency" });
        let mut definition = serde_json::to_value(voice(json!([]))).unwrap();
        definition["inputs"] = inputs.iter().map(port).collect();
        let mut factory = factory("v", definition);
        factory.registry = ModuleRegistry::default();
        let built = factory.build(48_000, &json!({ "voice_count": 2 })).unwrap();
        built.module.module().inputs().contains(&"note_off")
    };
    assert!(takes_note_off(&["frequency", "gate"]));
    assert!(!takes_note_off(&["pitch", "gate"]));
    assert!(!takes_note_off(&["frequency", "level"]));
}

#[test]
fn a_request_the_voices_cannot_play_is_refused_saying_why() {
    let plain = voice(json!([]));
    let refused = |definition: &Invention, config: serde_json::Value| {
        let asked = requested("v", definition, &config);
        asked.err().unwrap_or_else(|| panic!("{config} was taken"))
    };
    for count in [json!(0), json!(2.5), json!(MAX_VOICES + 1), json!("4")] {
        let why = refused(&plain, json!({ "voice_count": count }));
        assert!(why.contains("a whole number from 1 to"), "{why}");
    }
    let why = refused(&plain, json!({ "voice_count": 2, "reuse_pitch": "yes" }));
    assert!(why.contains("must be true or false"), "{why}");
    for key in ["voice_count", "reuse_pitch"] {
        let own = voice(json!([{ "name": key, "module": "osc", "control": "frequency" }]));
        let why = refused(&own, json!({ "voice_count": 2, key: 2 }));
        assert!(why.contains("exposes a control named"), "{why}");
    }
    let mut silent = plain.clone();
    silent.inputs.clear();
    let why = refused(&silent, json!({ "voice_count": 2 }));
    assert!(why.contains("takes none of them"), "{why}");
}

#[test]
fn a_refusal_from_a_voice_drops_its_generated_id() {
    let said = |error: &str| as_the_instance(&*Box::<dyn std::error::Error>::from(error));
    assert_eq!(said("module 'voice3': no key 'x'"), "no key 'x'");
    assert_eq!(said("module 'sum0': broke"), "broke");
    assert_eq!(said("module 'div': broke"), "broke");
    // An id the document chose is kept.
    for kept in ["module 'voices': broke", "module 'voice': x", "plain"] {
        assert_eq!(said(kept), kept);
    }
}

/// What building two voices of `definition`, as `v`, at `config` refuses.
fn refusal(definition: &Invention, mut config: serde_json::Value) -> String {
    config["voice_count"] = json!(2);
    let mut factory = factory("v", serde_json::to_value(definition).unwrap());
    factory.registry = ModuleRegistry::default();
    match factory.build(48_000, &config) {
        Ok(_) => panic!("{config} was taken"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn what_two_voices_refuse_is_worded_as_the_instances() {
    // A payload reaches one inner control only.
    let mut scale = voice(json!([{ "name": "scale", "module": "mel", "control": "degrees" }]));
    scale
        .modules
        .push(module(json!({ "id": "mel", "type": "melody" })));
    assert_eq!(
        refusal(&scale, json!({})),
        "control 'scale' carries a payload, which reaches one inner control only, so an \
         instance cannot play several voices of it"
    );
    // A name holding what ends a quoted id is refused in the raw words.
    scale.controls[0].name = "a': b".into();
    assert_eq!(
        refusal(&scale, json!({})),
        "Development control 'a': b': a payload control reaches exactly one inner control, \
         and 'a': b' already reaches 'voice0.a': b'"
    );
    // What the voice's own modules refuse names them, not the voice.
    let mut unknown = voice(json!([]));
    unknown
        .modules
        .push(module(json!({ "id": "x", "type": "nothing" })));
    assert_eq!(
        refusal(&unknown, json!({})),
        "module 'x': Unknown module type: nothing"
    );
    // Audio is looked for before any voice is built.
    let mut sampled = voice(json!([{ "name": "asset", "module": "s", "control": "asset" }]));
    sampled
        .modules
        .push(module(json!({ "id": "s", "type": "sample_player" })));
    let missing = refusal(&sampled, json!({ "asset": "no.such.pack@1.0.0:kick.wav" }));
    assert!(missing.contains("no.such.pack"), "{missing}");
    assert!(!missing.contains("module '"), "{missing}");
}

fn module(spec: serde_json::Value) -> crate::invention::ModuleSpec {
    serde_json::from_value(spec).unwrap()
}

#[test]
fn the_voices_are_never_a_development_of_the_document() {
    let document: Invention = serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "v", "definition": voice(json!([])) }],
        "modules": [{ "id": "a", "type": "v", "config": { "voice_count": 4 } }],
        "connections": []
    }))
    .unwrap();
    let declared = LoadedDevelopments::load(&document).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(document).unwrap();
    let state = runtime.state.lock().unwrap();
    // Exactly what the document declares: a timed reload compares these.
    assert_eq!(**state.developments.loaded(), declared);
    assert_eq!(
        runtime
            .modules
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["a"]
    );
}
