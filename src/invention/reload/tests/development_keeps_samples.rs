//! What a reload keeping a development instance's inner modules must not
//! keep of its samples: one other than the document's, written since, or
//! one no record vouches for (a name reaching several players). And an
//! edit keeping nothing starts the instance fresh, reading what its
//! modules hold.

use super::development_keeps::{peak, voiced};
use super::*;
use crate::invention::manual_backend::start_manual;
use crate::ControlWriteIntent;
use serde_json::{json, Value};

/// A wav file of 4800 frames, every one `value`, its name its `test`'s.
fn constant_wav(test: &str, value: f32) -> String {
    let name = format!("fugue-keeps-{}-{test}-{value}.wav", std::process::id());
    let path = std::env::temp_dir().join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for _ in 0..4800 {
        writer
            .write_sample((value * f32::from(i16::MAX)) as i16)
            .unwrap();
    }
    writer.finalize().unwrap();
    path.to_string_lossy().into_owned()
}

/// A development looping the sample at `asset`, beside `spares` lfos wired
/// to nothing, its sample exposed as `asset`.
fn sampler(asset: &str, spares: usize) -> Value {
    let mut modules = vec![json!({ "id": "player", "type": "sample_player",
        "config": { "asset": asset, "loop": true } })];
    modules.extend((0..spares).map(|n| json!({ "id": format!("spare{n}"), "type": "lfo" })));
    json!({
        "version": "1.0.0",
        "modules": modules,
        "connections": [],
        "inputs": [{ "name": "play", "to": "player", "to_port": "play" }],
        "outputs": [{ "name": "audio", "from": "player", "from_port": "audio_left" }],
        "controls": [{ "name": "asset", "module": "player", "control": "asset" }]
    })
}

#[test]
fn a_sample_written_since_is_not_kept_past_an_edit() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (up, down) = (constant_wav("written", 0.5), constant_wav("written", -0.5));
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(voiced(&sampler(&up, 1), json!({})))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    running.set_module_input("pad", "play", 1.0).unwrap();
    let mean = |heard: Vec<f32>| heard.iter().sum::<f32>() / heard.len() as f32;
    assert!(mean(pump.render(10)) > 0.25);
    running
        .snapshot()
        .set_control_with_intent(
            "pad",
            "asset",
            down.clone().into(),
            ControlWriteIntent::Perform,
        )
        .unwrap();
    // A sample swapped in plays from the next `play`.
    pump.render(2);
    running.set_module_input("pad", "play", 0.0).unwrap();
    pump.render(1);
    running.set_module_input("pad", "play", 1.0).unwrap();
    pump.render(1);
    assert!(mean(pump.render(10)) < -0.25, "the written sample plays");
    running
        .reload(voiced(&sampler(&up, 2), json!({})))
        .expect("reloads");
    // The document's sample, read and heard.
    assert_eq!(
        running.get_control("pad", "asset").unwrap(),
        up.clone().into()
    );
    pump.render(100);
    assert!(mean(pump.render(10)) > 0.25, "the document's sample plays");
    for path in [up, down] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn a_sample_name_shared_by_two_players_keeps_neither_past_an_edit() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (up, down) = (constant_wav("shared", 0.5), constant_wav("shared", -0.5));
    let shared = |spares: usize| voiced(&two_players(&up, &down, spares), json!({}));
    // The other player's sample written to both: the name reads it still.
    let heard = written_then_edited(shared(1), &down, shared(2));
    assert!(heard > 0.25, "the document's sample plays, not {heard}");
    for path in [up, down] {
        let _ = std::fs::remove_file(path);
    }
}

/// A development of two players under one sample name, looping `first`
/// (heard) and `second`, beside `spares` lfos wired to nothing.
fn two_players(first: &str, second: &str, spares: usize) -> Value {
    let mut definition = sampler(first, spares);
    definition["modules"].as_array_mut().unwrap().push(json!({
        "id": "other", "type": "sample_player",
        "config": { "asset": second, "loop": true }
    }));
    definition["inputs"].as_array_mut().unwrap().push(json!({
        "name": "play", "to": "other", "to_port": "play"
    }));
    definition["controls"].as_array_mut().unwrap().push(json!({
        "name": "asset", "module": "other", "control": "asset"
    }));
    definition
}

/// Plays `piece` at `first`, writes `second` to its `asset` and plays
/// that, then reloads `edited` and returns the mean of what follows.
fn written_then_edited(piece: Invention, second: &str, edited: Invention) -> f32 {
    let (runtime, _) = InventionBuilder::new(48_000).build(piece).unwrap();
    let (mut running, pump) = start_manual(runtime);
    running.set_module_input("pad", "play", 1.0).unwrap();
    let mean = |heard: Vec<f32>| heard.iter().sum::<f32>() / heard.len() as f32;
    assert!(mean(pump.render(10)) > 0.25);
    running
        .snapshot()
        .set_control_with_intent("pad", "asset", second.into(), ControlWriteIntent::Perform)
        .unwrap();
    pump.render(2);
    running.set_module_input("pad", "play", 0.0).unwrap();
    pump.render(1);
    running.set_module_input("pad", "play", 1.0).unwrap();
    pump.render(1);
    assert!(mean(pump.render(10)) < -0.25, "the written sample plays");
    running.reload(edited).expect("reloads");
    pump.render(100);
    mean(pump.render(10))
}

#[test]
fn a_sample_name_shared_inside_a_nested_development_keeps_it_from_being_kept() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (up, down) = (constant_wav("nested", 0.5), constant_wav("nested", -0.5));
    // The players' development nested in one exposing their name as one.
    let outer = |spares: usize| {
        let mut modules = vec![json!({ "id": "layers", "type": "layers" })];
        modules.extend((0..spares).map(|n| json!({ "id": format!("spare{n}"), "type": "lfo" })));
        json!({
            "version": "1.0.0",
            "developments": [{ "name": "layers", "definition": two_players(&up, &down, 0) }],
            "modules": modules,
            "connections": [],
            "inputs": [{ "name": "play", "to": "layers", "to_port": "play" }],
            "outputs": [{ "name": "audio", "from": "layers", "from_port": "audio" }],
            "controls": [{ "name": "asset", "module": "layers", "control": "asset" }]
        })
    };
    let heard = written_then_edited(
        voiced(&outer(1), json!({})),
        &down,
        voiced(&outer(2), json!({})),
    );
    assert!(heard > 0.25, "the document's sample plays, not {heard}");
    for path in [up, down] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn an_edit_keeping_nothing_starts_the_instance_fresh_inputs_and_all() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (up, down) = (constant_wav("nothing", 0.5), constant_wav("nothing", -0.5));
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(voiced(&sampler(&up, 0), json!({})))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    running.set_module_input("pad", "play", 1.0).unwrap();
    assert!(peak(&pump.render(10)) > 0.25);
    // Its one module changed, and declines to take over: as today, the
    // instance starts fresh and `play` with it.
    running
        .reload(voiced(&sampler(&down, 0), json!({})))
        .expect("reloads");
    // Once the old instance has glided out.
    pump.render(crate::invention::manual_backend::COME_IN);
    assert_eq!(peak(&pump.render(20)), 0.0, "nothing plays until `play`");
    for path in [up, down] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn two_names_for_one_player_keep_it_playing_through_an_edit() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let up = constant_wav("aliases", 0.5);
    let named_twice = |spares: usize| {
        let mut definition = sampler(&up, spares);
        definition["controls"].as_array_mut().unwrap().push(json!({
            "name": "asset", "module": "player", "control": "asset"
        }));
        voiced(&definition, json!({}))
    };
    let (runtime, _) = InventionBuilder::new(48_000).build(named_twice(1)).unwrap();
    let (mut running, pump) = start_manual(runtime);
    // A pulse starts the loop.
    running.set_module_input("pad", "play", 1.0).unwrap();
    pump.render(1);
    running.set_module_input("pad", "play", 0.0).unwrap();
    pump.render(10);
    running.reload(named_twice(2)).expect("reloads");
    let heard = pump.render(20);
    let mean = heard.iter().sum::<f32>() / heard.len() as f32;
    assert!(mean > 0.25, "the loop plays on, at {mean}");
    let _ = std::fs::remove_file(up);
}

#[test]
fn voices_ringing_out_a_sample_written_since_fade_at_an_edit() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (up, down) = (constant_wav("leaving", 0.5), constant_wav("leaving", -0.5));
    let mut voice = sampler(&up, 0);
    voice["inputs"] = json!([{ "name": "gate", "to": "player", "to_port": "play" }]);
    let pool = |config: Value| voiced(&voice, config);
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(pool(json!({ "voice_count": 2 })))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    running
        .snapshot()
        .set_control_with_intent(
            "pad",
            "asset",
            down.clone().into(),
            ControlWriteIntent::Perform,
        )
        .unwrap();
    pump.render(2);
    // Two notes, one to each voice.
    for _ in 0..2 {
        running.set_module_input("pad", "gate", 1.0).unwrap();
        pump.render(4);
        running.set_module_input("pad", "gate", 0.0).unwrap();
        pump.render(4);
    }
    let heard = pump.render(10);
    assert!(
        heard.iter().sum::<f32>() / 640.0 < -0.25,
        "the written sample plays"
    );
    running
        .reload(pool(json!({ "voice_count": 1 })))
        .expect("shrinks");
    pump.render(4);
    // Only how notes are given out changes; the voice ringing out holds a
    // sample the document no longer gives it.
    running
        .reload(pool(json!({ "voice_count": 1, "reuse_pitch": true })))
        .expect("edits");
    pump.render(100);
    let heard = pump.render(10);
    let mean = heard.iter().sum::<f32>() / heard.len() as f32;
    assert!(mean > -0.05, "the written sample rings on, at {mean}");
    for path in [up, down] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn an_instance_starting_fresh_reads_what_its_modules_hold() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    // One oscillator under two names; the edit changes it, and it starts
    // fresh.
    let tone = |waveform: &str| {
        json!({
            "version": "1.0.0",
            "modules": [{ "id": "osc", "type": "oscillator",
                "config": { "waveform": waveform, "frequency": 220.0 } }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }],
            "controls": [
                { "name": "pitch", "module": "osc", "control": "frequency" },
                { "name": "tune", "module": "osc", "control": "frequency" }
            ]
        })
    };
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(voiced(&tone("sine"), json!({})))
        .unwrap();
    let (mut running, pump) = start_manual(runtime);
    pump.render(4);
    running
        .reload(voiced(&tone("square"), json!({})))
        .expect("reloads");
    pump.render(2);
    running
        .snapshot()
        .set_control_with_intent("pad", "pitch", 330.0.into(), ControlWriteIntent::Perform)
        .unwrap();
    pump.render(2);
    assert_eq!(running.get_control("pad", "tune").unwrap(), 330.0.into());
}
