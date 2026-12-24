//! What an instance's config asks of its voices, and what is said of them.

use serde_json::json;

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
    assert_eq!(as_the_instance("module 'voice3': no key 'x'"), "no key 'x'");
    assert_eq!(as_the_instance("module 'sum0': broke"), "broke");
    assert_eq!(as_the_instance("module 'div': broke"), "broke");
    let payload = "Development control 'notes': a payload control reaches exactly one inner \
                   control, and 'notes' already reaches 'voice0.notes'";
    let said = as_the_instance(payload);
    assert!(
        said.starts_with("control 'notes' carries a payload"),
        "{said}"
    );
    assert!(!said.contains("voice0"), "{said}");
    // An id the document chose is kept.
    for kept in ["module 'voices': broke", "module 'voice': x", "plain"] {
        assert_eq!(as_the_instance(kept), kept);
    }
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
