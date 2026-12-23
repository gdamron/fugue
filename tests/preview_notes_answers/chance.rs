//! Chance modules and seeds: which pieces play differently each time.

use super::*;

fn melody_lane(id: &str) -> Value {
    json!({
        "id": id, "type": "melody", "clock_port": "beat", "clock_input": "gate",
        "config": { "root_note": 60 },
    })
}

fn melody() -> Value {
    piece(120.0, None, &[melody_lane("tune")], &[])
}

/// Eight steps with a note each, clocked on the beat.
fn plain_steps() -> Value {
    let pattern: Vec<Value> = (0..8).map(|i| json!({ "note": i })).collect();
    piece(
        120.0,
        None,
        &[step_lane("seq", pattern.into(), "beat")],
        &[],
    )
}

/// The same steps clocked by a chance module's first gate, so chance
/// decides which sixteenths sound and the notes come from the sequencer.
fn chance_steps() -> Value {
    let mut document = plain_steps();
    let connections = document["connections"].as_array_mut().unwrap();
    connections.retain(|c| !(c["from"] == "clock" && c["to"] == "seq"));
    connections.extend([
        json!({ "from": "clock", "from_port": "beat_x4", "to": "dice", "to_port": "clock" }),
        json!({ "from": "dice", "from_port": "gate_1", "to": "seq", "to_port": "clock" }),
    ]);
    document["modules"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": "dice", "type": "chance", "config": {} }));
    document
}

#[test]
fn a_chance_module_that_decides_the_notes_makes_them_one_possible_playing() {
    let first = answer(&chance_steps(), json!({ "bars": 8 }));
    assert!(!notes(&first).is_empty());
    assert!(notes(&first).iter().all(|n| n["module_id"] == "seq"));
    assert_eq!(first["chance"]["involved"], true);
    assert!(first["chance"]["modules"]
        .as_array()
        .unwrap()
        .contains(&json!("dice")));
    let message = first["chance"]["message"].as_str().unwrap();
    assert!(
        message.contains("one possible playing") && message.contains("seed"),
        "{message}"
    );

    let again = raw(&chance_steps(), json!({ "bars": 8, "seed": 11 })).unwrap();
    assert_eq!(
        raw(&chance_steps(), json!({ "bars": 8, "seed": 11 })).unwrap(),
        again
    );

    let shape = |seed: u64| -> Vec<(String, Value)> {
        notes(&answer(&chance_steps(), json!({ "bars": 8, "seed": seed })))
            .iter()
            .map(|n| (n["start_beats"].to_string(), n["pitch"].clone()))
            .collect()
    };
    let base = shape(0);
    let differing = [1, 2, 3, 4]
        .into_iter()
        .filter(|s| shape(*s) != base)
        .count();
    assert!(
        differing >= 3,
        "only {differing} of 4 other seeds changed the notes"
    );

    let plain = answer(&plain_steps(), json!({ "bars": 8 }));
    assert_eq!(plain["chance"]["involved"], false);
    assert_eq!(plain["chance"]["modules"], json!([]));
    let message = plain["chance"]["message"].as_str().unwrap();
    assert!(message.contains("chance") && !message.contains("one possible playing"));
    assert!(!message.contains("different seed"));
}

#[test]
fn the_seed_defaults_to_zero_is_echoed_and_moves_only_unseeded_chance() {
    let without = raw(&melody(), json!({ "bars": 8 })).unwrap();
    assert_eq!(
        raw(&melody(), json!({ "bars": 8, "seed": 0 })).unwrap(),
        without
    );
    assert_eq!(serde_json::from_str::<Value>(&without).unwrap()["seed"], 0);

    let pitches = |seed: u64| -> Vec<Value> {
        notes(&answer(&melody(), json!({ "bars": 8, "seed": seed })))
            .iter()
            .map(|n| n["pitch"].clone())
            .collect()
    };
    let base = pitches(0);
    let differing = (1..=8).filter(|s| pitches(*s) != base).count();
    assert!(
        differing >= 6,
        "only {differing} of 8 other seeds changed the melody"
    );

    let a = answer(&bass(&[]), json!({ "bars": 8, "seed": 1 }));
    let b = answer(&bass(&[]), json!({ "bars": 8, "seed": 2 }));
    assert_eq!(a["notes"], b["notes"]);
    assert_eq!((a["seed"].clone(), b["seed"].clone()), (json!(1), json!(2)));
    let largest = answer(
        &bass(&[]),
        json!({ "bars": 1, "seed": 9_007_199_254_740_991u64 }),
    );
    assert_eq!(largest["seed"], 9_007_199_254_740_991u64);
}

#[test]
fn chance_names_every_random_module_inside_developments_too() {
    let answer_for = |document: Value| answer(&document, json!({ "bars": 2 }));
    let melody_answer = answer_for(melody());
    assert_eq!(melody_answer["chance"]["involved"], true);
    assert_eq!(melody_answer["chance"]["modules"], json!(["tune"]));
    assert!(melody_answer["chance"]["message"]
        .as_str()
        .unwrap()
        .contains("seed"));
    let mixed = bass(&[
        json!({ "id": "dice", "type": "chance", "config": {} }),
        json!({ "id": "hiss", "type": "noise", "config": {} }),
    ]);
    let mixed = answer_for(mixed);
    assert_eq!(mixed["chance"]["involved"], true);
    let mut ids: Vec<String> = serde_json::from_value(mixed["chance"]["modules"].clone()).unwrap();
    ids.sort();
    assert_eq!(ids, ["dice", "hiss"]);
    let kinds = piece(
        120.0,
        None,
        &[melody_lane("tune_a"), melody_lane("tune_b")],
        &[json!({ "id": "dust", "type": "noise", "config": {} })],
    );
    let mut ids: Vec<String> =
        serde_json::from_value(answer_for(kinds)["chance"]["modules"].clone()).unwrap();
    ids.sort();
    assert_eq!(ids, ["dust", "tune_a", "tune_b"]);

    let mut wanderer = bass(&[json!({ "id": "inst", "type": "wanderer", "config": {} })]);
    wanderer["developments"] = json!([{ "name": "wanderer", "definition": {
        "version": "1.0.0", "title": "Wanderer",
        "modules": [{ "id": "inner_melody", "type": "melody", "config": { "root_note": 60 } }],
        "connections": [],
        "inputs": [{ "name": "gate", "to": "inner_melody", "to_port": "gate" }],
        "outputs": [{ "name": "frequency", "from": "inner_melody", "from_port": "frequency" }],
    }}]);
    let inner = answer_for(wanderer);
    assert_eq!(inner["chance"]["involved"], true);
    assert!(inner["chance"]["modules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id.as_str().unwrap().contains("inner_melody")));
}
