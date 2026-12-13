//! A reload that rebuilds a playing development instance keeps the inner
//! modules it leaves as they were: a held note plays on, the instance's
//! values return to the document's, and it is not reported carried.

use super::*;
use crate::invention::manual_backend::start_manual;

/// The pad voice as `pad`, into the dac.
fn piece(definition: &serde_json::Value) -> Invention {
    voiced(definition, serde_json::json!({}))
}

/// The pad voice as `pad` built from `config`, into the dac.
pub(super) fn voiced(definition: &serde_json::Value, config: serde_json::Value) -> Invention {
    let piece = serde_json::json!({
        "version": "1.0.0",
        "developments": [{ "name": "pad_voice", "definition": definition }],
        "modules": [
            { "id": "pad", "type": "pad_voice", "config": config },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "pad", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    });
    serde_json::from_value(piece).unwrap()
}

pub(super) fn pad() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap()
}

/// The pad voice with one more inner module, an lfo wired to nothing.
pub(super) fn spare() -> serde_json::Value {
    let mut spare = pad();
    spare["modules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "spare", "type": "lfo", "config": { "rate": 2.0 }
        }));
    spare
}

pub(super) fn peak(block: &[f32]) -> f32 {
    block.iter().fold(0.0, |peak, x| peak.max(x.abs()))
}

#[test]
fn a_definition_edit_keeps_the_held_note_and_the_documents_values() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (runtime, _) = InventionBuilder::new(48_000).build(piece(&pad())).unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(2);
    running.set_module_input("pad", "frequency", 220.0).unwrap();
    running.set_module_input("pad", "gate", 1.0).unwrap();
    running
        .set_control("pad", "release", ControlValue::Number(1.0))
        .unwrap();
    // Ten blocks: more than a cycle of the note.
    let before = peak(&pump.render(400)[390 * 64..]);
    assert_eq!(
        running.get_control("pad", "release").unwrap(),
        ControlValue::Number(1.0)
    );

    let report = running.reload(piece(&spare())).expect("reloads");
    assert_eq!(report.swapped, ["pad"]);
    assert!(report.carried.is_empty(), "{:?}", report.carried);
    // The document's value reads back at once, before the audio thread
    // has taken the kept modules over, and after.
    assert_eq!(
        running.get_control("pad", "release").unwrap(),
        ControlValue::Number(8.0)
    );
    let after = peak(&pump.render(10));
    assert!(
        after > 0.9 * before,
        "the note plays on: {before} -> {after}"
    );
    assert_eq!(
        running.get_control("pad", "release").unwrap(),
        ControlValue::Number(8.0)
    );
    // A write after the edit reaches the kept envelope, and reads back.
    running
        .set_control("pad", "release", ControlValue::Number(2.0))
        .unwrap();
    pump.render(1);
    assert_eq!(
        running.get_control("pad", "release").unwrap(),
        ControlValue::Number(2.0)
    );
}

#[test]
fn a_definition_edit_that_changes_every_inner_module_starts_fresh() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (runtime, _) = InventionBuilder::new(48_000).build(piece(&pad())).unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(2);
    running.set_module_input("pad", "frequency", 220.0).unwrap();
    running.set_module_input("pad", "gate", 1.0).unwrap();
    pump.render(400);
    // Every inner module renamed: none is kept.
    let mut renamed = pad();
    let renaming = |value: &mut serde_json::Value, key: &str| {
        let id = value[key].as_str().unwrap().to_string();
        value[key] = format!("{id}2").into();
    };
    for module in renamed["modules"].as_array_mut().unwrap() {
        renaming(module, "id");
    }
    for connection in renamed["connections"].as_array_mut().unwrap() {
        renaming(connection, "from");
        renaming(connection, "to");
    }
    for input in renamed["inputs"].as_array_mut().unwrap() {
        renaming(input, "to");
    }
    for output in renamed["outputs"].as_array_mut().unwrap() {
        renaming(output, "from");
    }
    for control in renamed["controls"].as_array_mut().unwrap() {
        renaming(control, "module");
    }
    let report = running.reload(piece(&renamed)).expect("reloads");
    assert_eq!(report.swapped, ["pad"]);
    // Once the old instance has glided out.
    pump.render(crate::invention::manual_backend::COME_IN);
    assert_eq!(peak(&pump.render(1)), 0.0, "a fresh pad starts silent");
}

/// The pad voice with an inner mixer between its vca and its output, at
/// `master`.
fn mixed(master: f64) -> serde_json::Value {
    let mut mixed = pad();
    mixed["modules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "out", "type": "mixer",
            "config": { "channel_count": 1, "levels": [1.0], "master": master }
        }));
    mixed["connections"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "from": "vca", "from_port": "audio", "to": "out", "to_port": "audio.0"
        }));
    mixed["outputs"] = serde_json::json!([
        { "name": "audio", "from": "out", "from_port": "audio_left" }
    ]);
    mixed
}

/// A note held on the pad as `definition`, reloaded as `edited` after 400
/// blocks when given: the 420 blocks heard.
fn held(definition: &serde_json::Value, edited: Option<serde_json::Value>) -> Vec<f32> {
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(piece(definition))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    running.set_module_input("pad", "frequency", 220.0).unwrap();
    running.set_module_input("pad", "gate", 1.0).unwrap();
    let mut heard = pump.render(400);
    if let Some(edited) = edited {
        running.reload(piece(&edited)).expect("reloads");
    }
    heard.extend(pump.render(20));
    heard
}

#[test]
fn a_changed_inner_mixer_glides_to_its_new_level_without_sounding_twice() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let alone = held(&mixed(1.0), None);
    let edited = held(&mixed(1.0), Some(mixed(0.5)));
    let edit = 400 * 64;
    assert_eq!(alone[..edit], edited[..edit]);
    // Never above what it was, sample by sample: the channel it kept is
    // not heard twice, as a departing tail and as its source again.
    for at in edit..edit + 960 {
        assert!(
            edited[at].abs() <= alone[at].abs() + 1.0e-6,
            "sample {at}: {} against {}",
            edited[at],
            alone[at]
        );
    }
    // It glides from where it was heard: a fresh mixer would halve it at
    // once.
    let sum = |heard: &[f32]| heard.iter().map(|x| x.abs()).sum::<f32>();
    let first = edit..edit + 32;
    assert!(sum(&edited[first.clone()]) > 0.9 * sum(&alone[first]));
    // And settles at its new level.
    for at in edit + 960..edit + 20 * 64 {
        assert!((edited[at] - 0.5 * alone[at]).abs() < 1.0e-6, "sample {at}");
    }
}

#[test]
fn an_instance_playing_voices_keeps_its_notes_through_an_edit() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let eight = |reuse: bool| serde_json::json!({ "voice_count": 8, "reuse_pitch": reuse });
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(voiced(&pad(), eight(false)))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(2);
    // Two notes, the first released into its long release, the second
    // held.
    for (frequency, gate) in [(220.0, 1.0), (220.0, 0.0), (330.0, 1.0)] {
        running
            .set_module_input("pad", "frequency", frequency)
            .unwrap();
        running.set_module_input("pad", "gate", gate).unwrap();
        pump.render(100);
    }
    let before = peak(&pump.render(10));
    for (edited, config) in [(spare(), eight(false)), (spare(), eight(true))] {
        let report = running.reload(voiced(&edited, config)).expect("reloads");
        assert_eq!(report.swapped, ["pad"]);
        assert!(report.carried.is_empty(), "{:?}", report.carried);
        let after = peak(&pump.render(10));
        assert!(
            after > 0.9 * before,
            "the notes play on: {before} -> {after}"
        );
    }
    // A note off after the edits ends the held note, on the voice that
    // holds it.
    running.set_module_input("pad", "gate", 0.0).unwrap();
    pump.render(1);
    assert_eq!(
        running.get_control("pad", "release").unwrap(),
        ControlValue::Number(8.0)
    );
}

/// The largest sample-to-sample step of `heard` over `span`.
pub(super) fn largest_step(heard: &[f32], span: std::ops::Range<usize>) -> f32 {
    span.map(|at| (heard[at] - heard[at - 1]).abs())
        .fold(0.0, f32::max)
}

/// Four notes on the pad at four voices, each released into its long
/// release; then a shrink to two voices, and `then` (each a definition and
/// the instance's config, reloaded in turn) landing in the same block. Ten
/// blocks before the shrink, and twenty from it on.
pub(super) fn shrunk_then(then: &[(serde_json::Value, serde_json::Value)]) -> Vec<f32> {
    let four = serde_json::json!({ "voice_count": 4 });
    let two = serde_json::json!({ "voice_count": 2 });
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(voiced(&pad(), four))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(2);
    for frequency in [220.0, 277.0, 330.0, 440.0] {
        running
            .set_module_input("pad", "frequency", frequency)
            .unwrap();
        running.set_module_input("pad", "gate", 1.0).unwrap();
        pump.render(50);
        running.set_module_input("pad", "gate", 0.0).unwrap();
        pump.render(10);
    }
    let mut heard = pump.render(10);
    running.reload(voiced(&pad(), two)).expect("shrinks");
    for (definition, config) in then {
        running
            .reload(voiced(definition, config.clone()))
            .expect("edits");
    }
    heard.extend(pump.render(20));
    heard
}

#[test]
fn voices_ringing_out_fade_at_an_edit_landing_with_the_shrink() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let two = serde_json::json!({ "voice_count": 2 });
    let ringing = shrunk_then(&[]);
    let edited = shrunk_then(&[(spare(), two)]);
    let edit = 10 * 64;
    assert_eq!(ringing[..edit], edited[..edit]);
    // They fade from where they were heard: no step at the edit larger
    // than the music's own.
    let theirs = largest_step(&ringing, edit - 64..edit + 64);
    let step = largest_step(&edited, edit..edit + 64);
    assert!(
        step <= 1.5 * theirs + 1.0e-4,
        "a step of {step} at the edit, against {theirs}"
    );
}
