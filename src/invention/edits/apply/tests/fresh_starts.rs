//! What an edit batch does to a playing development instance it rebuilds:
//! a single `swap_module` changing only `voice_count` carries the voices
//! ringing, and every other rebuild starts it fresh, whatever the net
//! change (`reload/tests/development_keeps.rs` holds what a reload keeps).

use super::*;

/// The pad voice's definition, as its file spells it.
const PAD: &str = include_str!("../../../../../tests/fixtures/voices/pad_voice.json");

/// The pad voice at eight voices as `pad`, into the dac.
fn piece() -> Invention {
    piece_of(PAD)
}

/// [`piece`], its pad voice defined by `definition`.
fn piece_of(definition: &str) -> Invention {
    let definition: serde_json::Value = serde_json::from_str(definition).unwrap();
    let piece = json!({
        "version": "1.0.0",
        "developments": [{ "name": "pad_voice", "definition": definition }],
        "modules": [
            { "id": "pad", "type": "pad_voice", "config": { "voice_count": 8 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "pad", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    });
    serde_json::from_value(piece).unwrap()
}

/// Twenty milliseconds, in 64-frame blocks.
const WINDOW: usize = 15;

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Holds a note on the pad, applies `batch`, and returns the carried ids
/// and the level after the batch against the level before, in dB.
fn edited(batch: &str) -> (Vec<String>, f32) {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(piece()).unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(2);
    running.set_module_input("pad", "frequency", 220.0).unwrap();
    running.set_module_input("pad", "gate", 1.0).unwrap();
    let before = rms(&pump.render(400)[(400 - WINDOW) * 64..]);
    let edits: Vec<StructuralEdit> = serde_json::from_str(batch).unwrap();
    let report = running.apply_edits(&edits).expect("the batch commits");
    // Past the 10 ms in which a rebuilt instance's audio comes in, the old
    // one's gliding out.
    pump.render(crate::invention::manual_backend::COME_IN);
    let after = rms(&pump.render(WINDOW));
    assert!(before > 1e-3, "the note sounds before the batch: {before}");
    (report.carried, 20.0 * (after.max(1e-9) / before).log10())
}

fn assert_cut(batch: &str) {
    let (carried, change) = edited(batch);
    assert!(carried.is_empty(), "{batch}: carried {carried:?}");
    assert!(change <= -20.0, "{batch}: starts fresh, {change} dB");
}

const WIRE: &str =
    r#"{"op":"connect","from":"pad","from_port":"audio","to":"dac","to_port":"audio"}"#;

#[test]
fn one_count_only_swap_carries_the_ringing_voices() {
    let (carried, change) = edited(
        r#"[{"op":"swap_module","id":"pad","module_type":"pad_voice","config":{"voice_count":12}}]"#,
    );
    assert_eq!(carried, ["pad"]);
    assert!(change.abs() <= 3.0, "rings on: {change} dB");
}

#[test]
fn a_count_only_swap_still_carries_after_a_reload_that_rebuilt_nothing() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(piece()).unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(2);
    running.set_module_input("pad", "frequency", 220.0).unwrap();
    running.set_module_input("pad", "gate", 1.0).unwrap();
    pump.render(50);
    // As a client that parses the document and writes it again spells it,
    // with a change to what the definition shows and none to what it builds.
    let respelled = PAD.replace("1500.0", "1500").replace("1600.0", "1600");
    assert_ne!(respelled, PAD);
    let mut sent: serde_json::Value = serde_json::from_str(&respelled).unwrap();
    sent["keywords"] = json!(["warm"]);
    let report = running
        .reload(piece_of(&sent.to_string()))
        .expect("reloads");
    assert!(report.swapped.is_empty(), "{report:?}");
    pump.render(10);

    let swap = r#"[{"op":"swap_module","id":"pad","module_type":"pad_voice","config":{"voice_count":12}}]"#;
    let edits: Vec<StructuralEdit> = serde_json::from_str(swap).unwrap();
    let report = running.apply_edits(&edits).expect("the batch commits");
    assert_eq!(report.carried, ["pad"]);
}

#[test]
fn removing_and_adding_at_another_count_starts_fresh() {
    assert_cut(&format!(
        r#"[{{"op":"remove_module","id":"pad"}},
            {{"op":"add_module","id":"pad","module_type":"pad_voice","config":{{"voice_count":12}}}},
            {WIRE}]"#
    ));
}

#[test]
fn a_swap_changing_more_than_the_count_starts_fresh() {
    assert_cut(
        r#"[{"op":"swap_module","id":"pad","module_type":"pad_voice",
             "config":{"voice_count":8,"reuse_pitch":true}}]"#,
    );
}

#[test]
fn a_second_swap_or_a_swap_after_a_re_add_starts_fresh() {
    let swap = |count: usize| {
        format!(
            r#"{{"op":"swap_module","id":"pad","module_type":"pad_voice","config":{{"voice_count":{count}}}}}"#
        )
    };
    assert_cut(&format!("[{}, {}]", swap(12), swap(16)));
    // Away to another type and back, at a new count.
    assert_cut(&format!(
        r#"[{{"op":"swap_module","id":"pad","module_type":"oscillator"}}, {}]"#,
        swap(12)
    ));
    assert_cut(&format!(
        r#"[{{"op":"remove_module","id":"pad"}},
            {{"op":"add_module","id":"pad","module_type":"pad_voice","config":{{"voice_count":8}}}},
            {WIRE}, {}]"#,
        swap(12)
    ));
}
