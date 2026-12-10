//! A development instance's `voice_count` as the document holds it: what
//! is refused, how it is saved, and the core it needs.

mod development_voices_support;

use development_voices_support::*;
use fugue::{Invention, RenderEngine};
use serde_json::{json, Value};

fn refused(document: &Value) -> String {
    let mut engine = RenderEngine::new(RATE);
    match engine.load_json(&document.to_string()) {
        Ok(()) => panic!("{document} should be refused"),
        Err(error) => error.to_string(),
    }
}

/// The written arpeggio with the pad's config replaced by `config`.
fn pad_config(config: Value) -> Value {
    let mut document = written(8, json!({}), &[]);
    document["modules"][2]["config"] = config;
    document
}

#[test]
fn a_count_outside_one_to_sixteen_or_not_whole_is_refused() {
    for count in [json!(0), json!(17), json!(2.5), json!("8"), json!(null)] {
        let error = refused(&pad_config(json!({ "voice_count": count })));
        assert!(error.contains("module 'pad'"), "{error}");
        assert!(
            error.contains("voice_count must be a whole number from 1 to 16"),
            "{error}"
        );
    }
}

#[test]
fn a_builtin_without_its_own_voice_count_refuses_it() {
    let document = json!({ "modules": [
        { "id": "osc", "type": "oscillator", "config": { "voice_count": 4 } },
        { "id": "dac", "type": "dac" }
    ], "connections": [] });
    let error = refused(&document);
    assert!(error.contains("module 'osc'"), "{error}");
    assert!(error.contains("no key 'voice_count'"), "{error}");
    assert!(
        error.contains("only a development instance takes it"),
        "{error}"
    );
    // A divisi's own count is its own.
    let divisi = json!({ "modules": [
        { "id": "div", "type": "divisi", "config": { "voice_count": 4 } }
    ], "connections": [] });
    engine(&divisi);
}

#[test]
fn a_development_taking_no_notes_refuses_it() {
    let mut document = pad_config(json!({ "voice_count": 4 }));
    document["developments"][0]["definition"]["inputs"] = json!([
        { "name": "pedal", "to": "sus", "to_port": "pedal" }
    ]);
    document["connections"] = json!([]);
    let error = refused(&document);
    assert!(error.contains("module 'pad'"), "{error}");
    assert!(error.contains("voice_count"), "{error}");
    assert!(error.contains("takes none of them"), "{error}");
}

#[test]
fn a_development_exposing_a_control_of_the_name_refuses_the_key() {
    for key in ["voice_count", "reuse_pitch"] {
        let exposed = [json!({ "name": key, "module": "env", "control": "attack" })];
        let mut config = json!({ "voice_count": 4 });
        config[key] = json!(true);
        if key == "voice_count" {
            config[key] = json!(4);
        }
        let mut document = written(4, json!({}), &exposed);
        document["modules"][2]["config"] = config;
        let error = refused(&document);
        assert!(error.contains("module 'pad'"), "{error}");
        assert!(
            error.contains(&format!("exposes a control named {key}")),
            "{error}"
        );
        // An instance not setting the key plays the one voice as before;
        // without voice_count, a reuse_pitch control stays its own.
        let mut own = json!({});
        if key == "reuse_pitch" {
            own[key] = json!(0.5);
        }
        document["modules"][2]["config"] = own;
        let engine = engine(&document);
        assert!(engine.load_warnings().is_empty());
    }
}

#[test]
fn reuse_pitch_without_voice_count_is_refused() {
    let error = refused(&pad_config(json!({ "reuse_pitch": true })));
    assert!(error.contains("module 'pad'"), "{error}");
    assert!(
        error.contains("reuse_pitch is taken only beside voice_count"),
        "{error}"
    );
    let error = refused(&pad_config(json!({ "voice_count": 2, "reuse_pitch": 1 })));
    assert!(
        error.contains("reuse_pitch must be true or false"),
        "{error}"
    );
}

#[test]
fn a_refusal_from_inside_the_voices_names_the_instance_alone() {
    let error = refused(&pad_config(json!({ "voice_count": 4, "loudness": 3 })));
    assert!(error.starts_with("module 'pad': "), "{error}");
    assert!(error.contains("loudness"), "{error}");
    assert!(!names_generated(&error), "{error}");
}

#[test]
fn a_saved_piece_keeps_the_count_and_declares_the_core_that_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pad.json");
    let engine = engine(&written(8, json!({ "warmth": 1200 }), &[]));
    let before = engine.document().unwrap();
    before.save_to_file(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!names_generated(&text), "{text}");
    let saved: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved["minimum_core_version"], "2026.12.0");
    assert_eq!(
        saved["modules"][2]["config"],
        json!({ "voice_count": 8, "warmth": 1200 })
    );
    assert_eq!(saved["modules"].as_array().unwrap().len(), 5);

    // Loaded again, the document is what was saved, and saves byte for
    // byte as it did.
    let mut again = RenderEngine::new(RATE);
    again
        .load_invention(Invention::from_file(path.to_str().unwrap()).unwrap())
        .unwrap();
    let reloaded = again.document().unwrap();
    let mut expected = before.clone();
    expected.declare_minimum_core();
    assert_eq!(reloaded.to_json().unwrap(), expected.to_json().unwrap());
    let second = dir.path().join("again.json");
    reloaded.save_to_file(&second).unwrap();
    assert_eq!(std::fs::read_to_string(&second).unwrap(), text);
}

#[test]
fn only_a_development_instance_s_count_needs_the_newer_core() {
    let minimum = |document: &Value| {
        let invention: Invention = serde_json::from_value(document.clone()).unwrap();
        invention.features_minimum_core().map(|v| v.to_string())
    };
    let divisi = json!({ "modules": [
        { "id": "div", "type": "divisi", "config": { "voice_count": 4 } }
    ], "connections": [] });
    assert_eq!(minimum(&divisi), None);
    let mut plain = written(8, json!({}), &[]);
    plain["modules"][2]["config"] = json!({});
    assert_eq!(minimum(&plain), None);
    assert_eq!(
        minimum(&written(8, json!({}), &[])).as_deref(),
        Some("2026.12.0")
    );
    // An instance inside an inline definition, of a development the
    // enclosing document declares.
    let nested = json!({
        "developments": [
            { "name": "pad", "definition": pad_voice(&[]) },
            { "name": "ensemble", "definition": { "modules": [
                { "id": "p", "type": "pad", "config": { "voice_count": 2 } }
            ], "connections": [] }}
        ],
        "modules": [{ "id": "e", "type": "ensemble" }],
        "connections": []
    });
    assert_eq!(minimum(&nested).as_deref(), Some("2026.12.0"));
}

#[test]
fn a_write_kept_across_a_count_only_swap_is_saved() {
    use fugue::rpc::StructuralEdit;
    let document = written(8, json!({}), &[]);
    let mut engine = engine(&document);
    render(&mut engine, 0.2);
    let mut config = document["modules"][2]["config"].clone();
    config["voice_count"] = json!(16);
    let report = engine
        .apply_edits(&[
            StructuralEdit::SetControl {
                module_id: "pad".into(),
                key: "warmth".into(),
                value: fugue::ControlValue::Number(900.0),
            },
            StructuralEdit::SwapModule {
                id: "pad".into(),
                module_type: "pad".into(),
                config,
            },
        ])
        .unwrap();
    assert_eq!(report.batch.carried, ["pad"]);
    let (saved, _) = engine.document_with_epoch();
    let saved = serde_json::to_value(saved.expect("a document")).unwrap();
    let pad = &saved["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "pad")
        .unwrap()["config"];
    assert_eq!(pad["voice_count"], json!(16), "{pad}");
    assert_eq!(
        pad["warmth"].as_f64(),
        Some(900.0),
        "the write plays on and is saved: {pad}"
    );
}

#[test]
fn the_last_write_around_a_count_only_swap_is_saved() {
    use fugue::rpc::StructuralEdit;
    let document = written(8, json!({}), &[]);
    let mut engine = engine(&document);
    render(&mut engine, 0.2);
    let mut config = document["modules"][2]["config"].clone();
    config["voice_count"] = json!(16);
    let warmth = |value: f32| StructuralEdit::SetControl {
        module_id: "pad".into(),
        key: "warmth".into(),
        value: fugue::ControlValue::Number(value),
    };
    let swap = StructuralEdit::SwapModule {
        id: "pad".into(),
        module_type: "pad".into(),
        config,
    };
    // A write after the swap leaves its final config other than the
    // running one's but for the count: it is rebuilt fresh, with every
    // write, carried or not.
    engine
        .apply_edits(&[warmth(900.0), swap, warmth(1500.0)])
        .unwrap();
    let (saved, _) = engine.document_with_epoch();
    let saved = serde_json::to_value(saved.expect("a document")).unwrap();
    let modules = saved["modules"].as_array().unwrap();
    let pad = &modules.iter().find(|m| m["id"] == "pad").unwrap()["config"];
    assert_eq!(
        pad["warmth"].as_f64(),
        Some(1500.0),
        "the last write stands: {pad}"
    );
}
