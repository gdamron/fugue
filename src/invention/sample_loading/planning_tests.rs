//! Planning what a piece's `"as_needed"` instruments play, and loading
//! only that.

use serde_json::{json, Value};

use super::plan::plan;
use super::tests::{piece, rendered, two_zones, write_wav};
use crate::invention::{Invention, InventionBuilder};
use crate::RenderEngine;

fn lane(id: &str, config: Value) -> Value {
    json!({ "id": id, "type": "step_sequencer", "config": config })
}

fn sampler(id: &str) -> Value {
    json!({ "id": id, "type": "sample_instrument", "config": {} })
}

fn wire(from: &str, from_port: &str, to: &str, to_port: &str) -> Value {
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

fn lanes_piece(modules: Vec<Value>, connections: Vec<Value>) -> Invention {
    let document = json!({ "version": "1.0.0", "modules": modules, "connections": connections });
    Invention::from_json(&document.to_string()).unwrap()
}

fn planned(invention: &Invention, path: &str) -> Option<super::plan::Plan> {
    let registry = InventionBuilder::new(48_000)
        .register_developments_only(invention)
        .unwrap();
    plan(&registry, invention, &[path.to_string()]).remove(path)
}

/// A clock at `bpm`, a lane of `steps` on `port`, playing `keys`.
fn one_lane(bpm: f64, port: &str, steps: u64) -> Invention {
    lanes_piece(
        vec![
            json!({ "id": "clock", "type": "clock", "config": { "bpm": bpm } }),
            lane("seq", json!({ "step_count": steps })),
            sampler("keys"),
        ],
        vec![
            wire("clock", port, "seq", "clock"),
            wire("seq", "gate", "keys", "gate"),
            wire("seq", "frequency", "keys", "frequency"),
        ],
    )
}

#[test]
fn a_lane_turns_over_its_steps_at_the_clock_output_s_rate() {
    let plan = planned(&one_lane(120.0, "beat", 16), "keys").unwrap();
    assert_eq!(plan.seconds, 8.0);
    assert_eq!(plan.sources, vec!["seq".to_string()]);
    let plan = planned(&one_lane(120.0, "beat_x8", 16), "keys").unwrap();
    assert_eq!(plan.seconds, 1.0);
    let plan = planned(&one_lane(60.0, "beat_d4", 3), "keys").unwrap();
    assert_eq!(plan.seconds, 12.0);
}

#[test]
fn a_turn_past_the_preview_or_an_unknown_output_plans_nothing() {
    assert!(planned(&one_lane(12.0, "beat", 64), "keys").is_none());
    assert!(planned(&one_lane(120.0, "bpm", 16), "keys").is_none());
}

#[test]
fn lanes_of_different_lengths_turn_together_at_their_least_common_multiple() {
    let invention = lanes_piece(
        vec![
            json!({ "id": "clock", "type": "clock", "config": { "bpm": 60 } }),
            lane("notes", json!({ "step_count": 4 })),
            lane("touch", json!({ "step_count": 6 })),
            sampler("keys"),
        ],
        vec![
            wire("clock", "beat", "notes", "clock"),
            wire("clock", "beat", "touch", "clock"),
            wire("notes", "gate", "keys", "gate"),
            wire("notes", "frequency", "keys", "frequency"),
            wire("touch", "velocity", "keys", "velocity"),
        ],
    );
    let plan = planned(&invention, "keys").unwrap();
    assert_eq!(plan.seconds, 12.0);
    let mut sources = plan.sources;
    sources.sort();
    assert_eq!(sources, ["notes", "touch"]);
}

#[test]
fn a_lane_playing_once_plays_through_then_rests() {
    let invention = lanes_piece(
        vec![
            json!({ "id": "clock", "type": "clock", "config": { "bpm": 60 } }),
            json!({ "id": "seq", "type": "cell_sequencer", "config": {
                "mode": "one_shot", "step_count": 4,
                "cells": [[{ "note": 0 }], [{ "note": 2 }], [{ "note": 4 }]] } }),
            sampler("keys"),
        ],
        vec![
            wire("clock", "beat", "seq", "clock"),
            wire("seq", "gate", "keys", "gate"),
        ],
    );
    // Three cells of four steps, then one turn of silence.
    assert_eq!(planned(&invention, "keys").unwrap().seconds, 13.0);
}

#[test]
fn an_unpatched_gate_a_patched_clock_or_a_scheduler_plans_nothing() {
    let unpatched = lanes_piece(
        vec![
            json!({ "id": "clock", "type": "clock", "config": {} }),
            sampler("keys"),
        ],
        vec![],
    );
    assert!(planned(&unpatched, "keys").is_none());

    let mut driven = one_lane(120.0, "beat", 16);
    driven
        .modules
        .push(serde_json::from_value(json!({ "id": "lfo", "type": "lfo", "config": {} })).unwrap());
    driven
        .connections
        .push(serde_json::from_value(wire("lfo", "output", "clock", "bpm")).unwrap());
    assert!(planned(&driven, "keys").is_none());

    let mut scheduled = one_lane(120.0, "beat", 16);
    scheduled.modules.push(
        serde_json::from_value(
            json!({ "id": "sched", "type": "control_scheduler", "config": { "schedule": [] } }),
        )
        .unwrap(),
    );
    assert!(planned(&scheduled, "keys").is_none());
}

#[test]
fn a_sampler_inside_a_development_is_traced_through_its_inputs() {
    let definition = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "touch", "type": "curve", "config": {} },
            sampler("strings"),
        ],
        "connections": [wire("touch", "output", "strings", "velocity")],
        "inputs": [
            { "name": "gate", "to": "strings", "to_port": "gate" },
            { "name": "frequency", "to": "strings", "to_port": "frequency" },
            { "name": "velocity", "to": "touch", "to_port": "input" }
        ],
        "outputs": [{ "name": "audio", "from": "strings", "from_port": "audio_left" }]
    });
    let mut document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            lane("seq", json!({ "step_count": 8 })),
            { "id": "piano", "type": "voice", "config": {} },
        ],
        "connections": [
            wire("clock", "beat", "seq", "clock"),
            wire("seq", "gate", "piano", "gate"),
            wire("seq", "frequency", "piano", "frequency"),
            wire("seq", "velocity", "piano", "velocity"),
        ],
    });
    document["developments"] = json!([{ "name": "voice", "definition": definition }]);
    let invention = Invention::from_json(&document.to_string()).unwrap();
    let plan = planned(&invention, "piano/strings").unwrap();
    assert_eq!(plan.seconds, 4.0);
    let mut sources = plan.sources;
    sources.sort();
    assert_eq!(sources, ["piano", "seq"]);
}

/// [`piece`] with its lane playing only the low zone's notes.
fn low_piece(zones: &Value, loading: &str) -> String {
    let mut document: Value = serde_json::from_str(&piece(zones, loading)).unwrap();
    let seq = (document["modules"].as_array_mut().unwrap().iter_mut())
        .find(|module| module["id"] == "seq")
        .unwrap();
    seq["config"]["pattern"] = json!([{ "note": 0 }, { "note": 3 }, { "note": 7 }]);
    document.to_string()
}

#[test]
fn a_piece_on_lanes_loads_only_the_zones_its_notes_reach_and_sounds_as_all() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut lazy = RenderEngine::new(48_000);
    lazy.load_json(&low_piece(&zones, "as_needed")).unwrap();
    let mut all = RenderEngine::new(48_000);
    all.load_json(&low_piece(&zones, "all")).unwrap();
    // The lane plays the instance on the left and the sampler of its own
    // only low; nothing feeds the instance on the right, whose notes can
    // only be written, so it loads both.
    let report = lazy.sample_loading();
    assert_eq!((report.recordings_named, report.recordings_held), (6, 4));
    let heard = rendered(&mut lazy, 96_000);
    assert!(heard.iter().any(|sample| sample.abs() > 0.01), "it plays");
    assert_eq!(heard, rendered(&mut all, 96_000));
    assert_eq!(lazy.sample_loading().missed_notes, 0);
}

#[test]
fn a_write_to_a_lane_that_plays_it_loads_every_zone_first() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&low_piece(&zones, "as_needed")).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 4);
    // The clock is not a source: its tempo moves no note to another zone.
    engine.set_control("clock", "bpm", 200.0.into()).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 4);
    engine.set_control("seq", "root_note", 72.0.into()).unwrap();
    let report = engine.sample_loading();
    assert_eq!(report.recordings_held, report.recordings_named);
    rendered(&mut engine, 48_000);
    assert_eq!(engine.sample_loading().missed_notes, 0);
}

#[test]
fn a_piece_whose_notes_cannot_be_known_loads_everything() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut document: Value = serde_json::from_str(&low_piece(&zones, "as_needed")).unwrap();
    let modules = document["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "dice", "type": "chance", "config": {} }));
    document["connections"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "from": "dice", "from_port": "gate_1", "to": "solo", "to_port": "gate" }));
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    let report = engine.sample_loading();
    // A chance anywhere makes every note unknowable: the instance on the
    // left, played by the lane alone, loads everything too.
    assert_eq!((report.recordings_named, report.recordings_held), (6, 6));
}

/// A development of its own clock, a lane over both zones and an
/// `"as_needed"` instrument, exposing the lane's length as `steps`; the
/// lane's first four steps play only the low zone.
fn riff_piece(zones: &Value, config: Value) -> String {
    let pattern: Vec<Value> = [0, 3, 7, 0, 24, 27, 24, 3]
        .iter()
        .map(|note| json!({ "note": note }))
        .collect();
    let definition = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 240 } },
            { "id": "seq", "type": "step_sequencer",
              "config": { "root_note": 48, "step_count": 4, "pattern": pattern } },
            { "id": "keys", "type": "sample_instrument", "config": zones }
        ],
        "connections": [
            wire("clock", "beat", "seq", "clock"),
            wire("seq", "gate", "keys", "gate"),
            wire("seq", "frequency", "keys", "frequency")
        ],
        "outputs": [{ "name": "audio", "from": "keys", "from_port": "audio_left" }],
        "controls": [{ "name": "steps", "module": "seq", "control": "step_count" }]
    });
    json!({
        "version": "1.0.0",
        "developments": [{ "name": "riff", "definition": definition }],
        "modules": [
            { "id": "riff", "type": "riff", "config": config },
            { "id": "out", "type": "dac", "config": {} }
        ],
        "connections": [wire("riff", "audio", "out", "audio_left")]
    })
    .to_string()
}

#[test]
fn a_lane_an_instance_sets_is_not_timed_from_its_definition() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&riff_piece(&zones, json!({}))).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 1);
    // Lengthened by its instance, it reaches the high zone too.
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(&riff_piece(&zones, json!({ "steps": 8 })))
        .unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 2);
    rendered(&mut engine, 4 * 48_000);
    assert_eq!(engine.sample_loading().missed_notes, 0);
}

#[test]
fn a_note_path_feeding_back_into_itself_loads_everything() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut document: Value = serde_json::from_str(&low_piece(&zones, "as_needed")).unwrap();
    let modules = document["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "a", "type": "curve", "config": {} }));
    modules.push(json!({ "id": "b", "type": "curve", "config": {} }));
    let connections = document["connections"].as_array_mut().unwrap();
    connections
        .retain(|connection| connection["to"] != "solo" || connection["to_port"] != "frequency");
    connections.extend([
        wire("seq", "frequency", "a", "value"),
        wire("b", "value", "a", "value"),
        wire("a", "value", "b", "value"),
        wire("a", "value", "solo", "frequency"),
    ]);
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    // The instance on the left still loads only the low zone.
    assert_eq!(engine.sample_loading().recordings_held, 5);
}

#[test]
fn planning_a_piece_records_nothing_before_it_plays() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let take = dir.path().join("take.wav");
    let mut document: Value = serde_json::from_str(&low_piece(&zones, "as_needed")).unwrap();
    (document["modules"].as_array_mut().unwrap()).push(json!({
        "id": "rec", "type": "audio_file_sink", "config": { "path": take.to_str().unwrap() }
    }));
    (document["connections"].as_array_mut().unwrap()).push(wire(
        "solo",
        "audio_left",
        "rec",
        "audio_left",
    ));
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 4);
    assert!(!take.exists(), "the planning copy recorded the piece");
}

#[test]
fn a_replayed_log_loads_every_zone_before_it_plays() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&low_piece(&zones, "as_needed")).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 4);
    // A transposition into the high zone, replayed at the first frame.
    let log = crate::RequestLog {
        sample_rate: 48_000,
        block_size: engine.block_size(),
        requests: vec![crate::LoggedRequest {
            sample: 0,
            module_id: "seq".into(),
            key: "root_note".into(),
            value: crate::LoggedValue::Integer(72),
            due: None,
            beat: None,
        }],
        ..crate::RequestLog::default()
    };
    engine.replay(&log).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 6);
    rendered(&mut engine, 48_000);
    assert_eq!(engine.replay_refused(), 0);
    assert_eq!(engine.sample_loading().missed_notes, 0);
}

#[test]
fn a_lane_an_instance_only_repatterns_is_still_planned_and_a_ranged_tempo_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    // A key that moves no timing: the copy plays the instance's own notes.
    let mut document: Value = serde_json::from_str(&riff_piece(&zones, json!({}))).unwrap();
    let definition = &mut document["developments"][0]["definition"];
    (definition["controls"].as_array_mut().unwrap())
        .push(json!({ "name": "notes", "module": "seq", "control": "root_note" }));
    document["modules"][0]["config"] = json!({ "notes": 72 });
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 1);
    rendered(&mut engine, 2 * 48_000);
    assert_eq!(engine.sample_loading().missed_notes, 0);

    // A tempo alias whose range holds the clock below its config.
    let mut document: Value = serde_json::from_str(&riff_piece(&zones, json!({}))).unwrap();
    let definition = &mut document["developments"][0]["definition"];
    (definition["controls"].as_array_mut().unwrap()).push(json!({
        "name": "tempo", "module": "clock", "control": "bpm",
        "range": { "min": 30, "max": 60 }
    }));
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 2);
}

/// The piece of [`low_piece`] with only the sampler of its own, loaded
/// as needed: it holds its low zone, not its high one.
fn solo_engine(zones: &Value) -> RenderEngine {
    let mut document: Value = serde_json::from_str(&low_piece(zones, "as_needed")).unwrap();
    let only_solo = |id: &Value| id != "left" && id != "right";
    (document["modules"].as_array_mut().unwrap()).retain(|module| only_solo(&module["id"]));
    (document["connections"].as_array_mut().unwrap())
        .retain(|connection| only_solo(&connection["from"]) && only_solo(&connection["to"]));
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    assert_eq!(engine.sample_loading().recordings_held, 1);
    engine
}

#[test]
fn removing_an_instrument_whose_recording_is_gone_goes_through_and_other_changes_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = solo_engine(&two_zones(dir.path()));
    std::fs::remove_file(dir.path().join("zone-1.wav")).unwrap();
    // A change that could bring the gone recording into reach is refused,
    // naming it, and the piece plays on as it was.
    let error = (engine.add_module("hum", "oscillator", &json!({})))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("zone-1.wav") && error.contains("'solo'"),
        "{error}"
    );
    let error = (engine.set_control("seq", "root_note", 72.0.into()))
        .unwrap_err()
        .to_string();
    assert!(error.contains("zone-1.wav"), "{error}");
    assert!(!engine
        .list_modules()
        .iter()
        .any(|module| module.id == "hum"));
    rendered(&mut engine, 48_000);
    assert_eq!(engine.sample_loading().missed_notes, 0);
    // Removing the instrument always goes through, and then so does the rest.
    engine.remove_module("solo").unwrap();
    assert_eq!(engine.sample_loading().instruments, 0);
    engine.add_module("hum", "oscillator", &json!({})).unwrap();
}

#[test]
fn writing_another_recording_over_a_gone_one_lets_changes_through_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = solo_engine(&two_zones(dir.path()));
    std::fs::remove_file(dir.path().join("zone-1.wav")).unwrap();
    let found = dir.path().join("found.wav");
    write_wav(&found, 0.5);
    engine
        .set_control("solo", "asset.1", found.to_str().unwrap().into())
        .unwrap();
    engine.set_control("seq", "root_note", 72.0.into()).unwrap();
    engine.add_module("hum", "oscillator", &json!({})).unwrap();
    let report = engine.sample_loading();
    assert_eq!(report.recordings_held, report.recordings_named);
    rendered(&mut engine, 48_000);
    assert_eq!(engine.sample_loading().missed_notes, 0);
}

#[test]
fn replacing_an_instrument_whose_recording_is_gone_goes_through() {
    let dir = tempfile::tempdir().unwrap();
    let engine = solo_engine(&two_zones(dir.path()));
    std::fs::remove_file(dir.path().join("zone-1.wav")).unwrap();
    let other = tempfile::tempdir().unwrap();
    engine
        .add_module("solo", "sample_instrument", &two_zones(other.path()))
        .unwrap();
    engine.set_control("seq", "root_note", 72.0.into()).unwrap();
}

#[test]
fn a_planning_copy_loads_nothing_for_an_instrument_loading_all() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut document: Value = serde_json::from_str(&low_piece(&zones, "as_needed")).unwrap();
    let solo = (document["modules"].as_array_mut().unwrap().iter_mut())
        .find(|module| module["id"] == "solo")
        .unwrap();
    solo["config"]["loading"] = "all".into();
    let mut mixed = RenderEngine::new(48_000);
    mixed.load_json(&document.to_string()).unwrap();
    // The two instances: the planned one on the left holds its low zone.
    let report = mixed.sample_loading();
    assert_eq!((report.instruments, report.recordings_held), (2, 3));
    let mut all = RenderEngine::new(48_000);
    all.load_json(&low_piece(&zones, "all")).unwrap();
    assert_eq!(rendered(&mut mixed, 96_000), rendered(&mut all, 96_000));
    assert_eq!(mixed.sample_loading().missed_notes, 0);
}
