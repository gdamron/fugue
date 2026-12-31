use serde_json::{json, Value};

use super::*;
use crate::invention::manual_backend::start_pumped;
use crate::invention::Invention;
use crate::rpc::StructuralEdit;
use crate::{ControlValue, RenderEngine, RunningInvention};

fn piece(picture: Option<Value>) -> Value {
    let mut document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 225.0 } },
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    });
    if let Some(picture) = picture {
        document["picture"] = picture;
    }
    document
}

fn rain() -> Value {
    json!({ "scene": "rain-on-glass", "rain": 0.5, "lamps": ["#ff9e42", null], "seed": 7 })
}

fn invention(document: &Value) -> Invention {
    Invention::from_json(&document.to_string()).unwrap()
}

fn refusal(picture: Value) -> String {
    Invention::from_json(&piece(Some(picture)).to_string())
        .unwrap_err()
        .to_string()
}

/// The picture `document` would save, as JSON.
fn saved(document: Option<Invention>) -> Value {
    let saved = document.unwrap().to_json().unwrap();
    serde_json::from_str::<Value>(&saved).unwrap()["picture"].take()
}

fn edits(list: Value) -> Vec<StructuralEdit> {
    serde_json::from_value(list).unwrap()
}

#[test]
fn a_picture_saves_as_written_and_a_document_without_one_saves_without_it() {
    for picture in [rain(), json!({}), json!({ "scene": "nobody-made-this" })] {
        let document = invention(&piece(Some(picture.clone())));
        assert_eq!(
            Value::Object(document.picture.clone().unwrap().fields().clone()),
            picture
        );
        assert_eq!(saved(Some(document)), picture);
    }
    let plain = invention(&piece(None)).to_json().unwrap();
    assert!(!plain.contains("picture"), "{plain}");
}

#[test]
fn what_is_not_an_object_is_refused_naming_the_picture() {
    for (picture, kind) in [
        (Value::Null, "null"),
        (json!(true), "true or false"),
        (json!(3), "a number"),
        (json!("rain-on-glass"), "a string"),
        (json!([{ "scene": "rain-on-glass" }]), "a list"),
    ] {
        let error = refusal(picture);
        assert!(error.starts_with("picture: "), "{error}");
        assert!(error.contains(&format!("not {kind} at line")), "{error}");
    }
}

#[test]
fn a_picture_is_refused_past_4096_bytes_however_it_is_spaced() {
    // `{"a":""}` is eight bytes, and an "é" is two.
    let of = |bytes: usize| json!({ "a": "é".repeat((bytes - 8) / 2) });
    assert_eq!(of(MAX_PICTURE_BYTES).to_string().len(), MAX_PICTURE_BYTES);
    let spaced = serde_json::to_string_pretty(&piece(Some(of(MAX_PICTURE_BYTES)))).unwrap();
    assert!(Invention::from_json(&spaced).is_ok());
    let error = refusal(of(MAX_PICTURE_BYTES + 2));
    assert!(error.contains("`picture`"), "{error}");
    assert!(error.contains("at most 4096 bytes"), "{error}");
    assert!(error.contains("this one is 4098"), "{error}");
}

#[test]
fn a_picture_is_not_part_of_what_a_document_builds_and_raises_no_minimum_core() {
    let (pictured, plain) = (invention(&piece(Some(rain()))), invention(&piece(None)));
    assert_ne!(pictured, plain);
    assert_eq!(pictured.as_built(), plain.as_built());
    let mut declared = pictured.clone();
    declared.declare_minimum_core();
    assert_eq!(declared, pictured);
}

fn position(running: &RunningInvention) -> f32 {
    match running.get_control("clock", "position") {
        Ok(ControlValue::Number(position)) => position,
        other => panic!("{other:?}"),
    }
}

/// A piece reloaded with another picture, or none, sounds sample for sample
/// as one left alone.
#[test]
fn changing_only_the_picture_live_rebuilds_nothing_and_is_not_heard() {
    let (mut running, pump) = start_pumped(invention(&piece(Some(rain()))));
    let (alone, unchanged) = start_pumped(invention(&piece(None)));
    assert_eq!(pump.render(300), unchanged.render(300));
    let started = position(&running);
    for picture in [Some(json!({ "scene": "music-box" })), None, Some(rain())] {
        let report = running.reload(invention(&piece(picture.clone()))).unwrap();
        assert!(
            report.added.is_empty()
                && report.removed.is_empty()
                && report.swapped.is_empty()
                && report.controls_updated.is_empty(),
            "{report:?}"
        );
        assert_eq!(pump.render(50), unchanged.render(50));
        assert_eq!(saved(running.document()), picture.unwrap_or_default());
    }
    assert!(position(&running) > started);
    running.stop();
    alone.stop();
}

/// A second render of the piece takes a reload as the first one's change, as
/// JSON, and its document follows.
#[test]
fn a_reload_hands_the_picture_on_to_a_second_render() {
    let [mut first, mut second] = [(); 2].map(|()| {
        let mut engine = RenderEngine::new(48_000);
        engine.load_json(&piece(Some(rain())).to_string()).unwrap();
        engine
    });
    for picture in [Some(json!({ "scene": "music-box" })), None, Some(rain())] {
        let change = first
            .reload(invention(&piece(picture.clone())))
            .unwrap()
            .change;
        let carried = serde_json::to_string(&change).unwrap();
        let report = second
            .apply_reload(serde_json::from_str(&carried).unwrap())
            .unwrap();
        assert!(report.swapped.is_empty(), "{report:?}");
        assert_eq!(second.document(), first.document());
        assert_eq!(saved(second.document()), picture.unwrap_or_default());
    }
}

#[test]
fn an_edit_or_a_reload_of_something_else_leaves_the_picture() {
    let grown = json!([
        { "op": "add_module", "id": "lfo", "module_type": "lfo", "config": {} },
        { "op": "swap_module", "id": "osc", "module_type": "noise", "config": {} },
        { "op": "remove_module", "id": "clock" }
    ]);
    let (mut running, pump) = start_pumped(invention(&piece(Some(rain()))));
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece(Some(rain())).to_string()).unwrap();
    running.apply_edits(&edits(grown.clone())).unwrap();
    engine.apply_edits(&edits(grown)).unwrap();
    pump.render(10);
    assert_eq!(saved(running.document_to_save()), rain());
    assert_eq!(saved(engine.document()), rain());

    let mut faster = piece(Some(rain()));
    faster["modules"][0]["config"]["bpm"] = json!(120.0);
    running.reload(invention(&faster)).unwrap();
    engine.reload(invention(&faster)).unwrap();
    assert_eq!(saved(running.document_to_save()), rain());
    assert_eq!(saved(engine.document()), rain());
    running.stop();
}

/// A definition's own picture is kept with it, and changing it rebuilds no
/// instance.
#[test]
fn a_development_keeps_its_own_picture_and_is_not_rebuilt_for_it() {
    let using = |picture: Value| {
        let mut voice = piece(Some(picture));
        voice["outputs"] = json!([{ "name": "audio", "from": "osc", "from_port": "audio" }]);
        invention(&json!({
            "version": "1.0.0",
            "developments": [{ "name": "voice", "definition": voice }],
            "modules": [{ "id": "one", "type": "voice" }, { "id": "dac", "type": "dac" }],
            "connections": [
                { "from": "one", "from_port": "audio", "to": "dac", "to_port": "audio" }
            ]
        }))
    };
    let (mut running, pump) = start_pumped(using(rain()));
    pump.render(10);
    let report = running
        .reload(using(json!({ "scene": "music-box" })))
        .unwrap();
    assert!(report.swapped.is_empty(), "{report:?}");
    let document = running.document().unwrap();
    assert_eq!(document.picture, None);
    let definition = document.developments[0].definition.as_deref().cloned();
    assert_eq!(saved(definition), json!({ "scene": "music-box" }));
    running.stop();
}
