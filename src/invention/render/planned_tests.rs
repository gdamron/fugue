//! A planned batch on an offline render reports, refuses and leaves its
//! document as the daemon's batch does, and the render edits a document it
//! is handed as the daemon edits its own.

use super::RenderEngine;
use crate::invention::builder::InventionBuilder;
use crate::invention::manual_backend::{start_manual, Pump, SAMPLE_RATE};
use crate::invention::runtime::RunningInvention;
use crate::rpc::{EditFailureReason, EditOp, StructuralEdit};
use crate::{Invention, ModuleRegistry};

/// Two voices into a mixer to the dac, one of them unwired, and a clock.
const DOCUMENT: &str = r#"{"version":"1.0.0","modules":[
    {"id":"osc","type":"oscillator","config":{"waveform":"sine","frequency":440.0}},
    {"id":"low","type":"oscillator","config":{"waveform":"triangle","frequency":110.0}},
    {"id":"mix","type":"mixer","config":{"levels":[0.5,0.5],"master":0.8}},
    {"id":"clock","type":"clock","config":{"bpm":120.0}},
    {"id":"dac","type":"dac"}],
  "layout":{"modules":{"low":{"x":5.0,"y":6.0}}},
  "connections":[
    {"from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"},
    {"from":"mix","from_port":"audio_left","to":"dac","to_port":"audio"}]}"#;

/// Each batch, as the daemon and the render should both take it.
const BATCHES: &[&str] = &[
    r#"[{"op":"add_module","id":"pad","module_type":"oscillator"}]"#,
    r#"[{"op":"add_module","id":"pad","module_type":"oscillator","config":{"frequency":220.0},"name":"Pad"}]"#,
    r#"[{"op":"remove_module","id":"low"}]"#,
    r#"[{"op":"remove_module","id":"osc"}]"#,
    r#"[{"op":"swap_module","id":"low","module_type":"noise"}]"#,
    r#"[{"op":"swap_module","id":"osc","module_type":"noise","config":{}}]"#,
    r#"[{"op":"connect","from":"low","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
    r#"[{"op":"disconnect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"}]"#,
    r#"[{"op":"set_control","module_id":"osc","key":"frequency","value":330.0}]"#,
    r#"[{"op":"move_modules","positions":{"osc":{"x":10.0,"y":20.0}}}]"#,
    r#"[{"op":"move_modules","positions":{"low":null}}]"#,
    r#"[{"op":"name_modules","names":{"osc":"Lead"}}]"#,
    r#"[{"op":"remove_module","id":"low"},{"op":"add_module","id":"low","module_type":"oscillator"}]"#,
    r#"[{"op":"add_module","id":"pad","module_type":"oscillator","name":"Pad"},
        {"op":"connect","from":"pad","from_port":"audio","to":"mix","to_port":"audio.1"},
        {"op":"move_modules","positions":{"pad":{"x":1.0,"y":2.0}}},
        {"op":"name_modules","names":{"osc":"Lead"}},
        {"op":"set_control","module_id":"pad","key":"frequency","value":330.0}]"#,
    r#"[{"op":"name_modules","names":{"low":"Bass"}},{"op":"remove_module","id":"low"}]"#,
];

/// The edit a refusal blames: its index, op and reason.
type Blamed = Option<(usize, EditOp, EditFailureReason)>;

/// Batches each refused, with the edit to blame and its reason.
const REFUSED: &[(&str, Blamed)] = &[
    (
        r#"[{"op":"move_modules","positions":{"nope":{"x":1.0,"y":2.0}}}]"#,
        Some((0, EditOp::MoveModules, EditFailureReason::UnknownModule)),
    ),
    (
        r#"[{"op":"name_modules","names":{"nope":"Lead"}}]"#,
        Some((0, EditOp::NameModules, EditFailureReason::UnknownModule)),
    ),
    (
        r#"[{"op":"move_modules","development":["nope"],"positions":{"osc":{"x":1.0,"y":2.0}}}]"#,
        Some((
            0,
            EditOp::MoveModules,
            EditFailureReason::UnknownDevelopment,
        )),
    ),
    (
        r#"[{"op":"remove_module","id":"low"},{"op":"name_modules","names":{"low":"Bass"}}]"#,
        Some((1, EditOp::NameModules, EditFailureReason::UnknownModule)),
    ),
    (
        r#"[{"op":"connect","from":"low","from_port":"nope","to":"mix","to_port":"audio.1"}]"#,
        Some((0, EditOp::Connect, EditFailureReason::UnknownPort)),
    ),
    (
        r#"[{"op":"add_module","id":"pad","module_type":"oscillator"},
            {"op":"move_modules","development":["nope"],"positions":{"osc":{"x":1.0,"y":2.0}}}]"#,
        None,
    ),
];

fn edits(json: &str) -> Vec<StructuralEdit> {
    serde_json::from_str(json).unwrap()
}

fn daemon() -> (RunningInvention, Pump) {
    let document = Invention::from_json(DOCUMENT).unwrap();
    let (runtime, _) = InventionBuilder::with_registry(SAMPLE_RATE, ModuleRegistry::default())
        .build(document)
        .unwrap();
    start_manual(runtime)
}

fn render() -> RenderEngine {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(DOCUMENT).unwrap();
    engine
}

fn json(document: Option<Invention>) -> serde_json::Value {
    serde_json::to_value(document.expect("a retained document")).unwrap()
}

#[test]
fn a_planned_batch_reports_and_keeps_its_document_as_the_daemon_does() {
    for batch in BATCHES {
        let (mut running, _pump) = daemon();
        let engine = render();
        let expected = running
            .apply_edits(&edits(batch))
            .unwrap_or_else(|e| panic!("{batch}: {e:?}"));
        let report = engine.apply_edits_planned(&edits(batch)).unwrap();
        assert_eq!(report.batch, expected, "{batch}");
        assert_eq!(json(engine.document()), json(running.document()), "{batch}");
    }
}

#[test]
fn a_planned_batch_is_refused_as_the_daemon_refuses_it_with_nothing_changed() {
    for (batch, blamed) in REFUSED {
        let (mut running, _pump) = daemon();
        let engine = render();
        let expected = running.apply_edits(&edits(batch)).unwrap_err();
        let error = engine.apply_edits_planned(&edits(batch)).unwrap_err();
        assert_eq!(error, expected, "{batch}");
        let edit = error.edit.as_ref().map(|e| (e.index, e.op, e.reason));
        assert_eq!(edit, *blamed, "{batch}");
        assert_eq!(
            json(engine.document()),
            json(render().document()),
            "{batch}"
        );
        // The batch that only an engine with no development documents
        // refuses is refused the same way unplanned.
        assert_eq!(engine.apply_edits(&edits(batch)).unwrap_err(), expected);
    }
}

#[test]
fn a_handed_document_is_edited_as_the_daemon_edits_its_own() {
    let engine = render();
    let before = Invention::from_json(DOCUMENT).unwrap();
    for batch in BATCHES {
        let (mut running, _pump) = daemon();
        running.apply_edits(&edits(batch)).unwrap();
        let edited = engine.edited_document(&before, &edits(batch)).unwrap();
        assert_eq!(json(Some(edited)), json(running.document()), "{batch}");
    }
    // Nothing changed in the render.
    assert_eq!(json(engine.document()), json(render().document()));
    for (batch, _) in REFUSED {
        let (mut running, _pump) = daemon();
        let expected = running.apply_edits(&edits(batch)).unwrap_err();
        let error = engine.edited_document(&before, &edits(batch)).unwrap_err();
        assert_eq!(error, expected, "{batch}");
    }
}

#[test]
fn an_unbuilt_edit_is_the_checked_edit_where_every_module_builds() {
    let engine = render();
    let before = Invention::from_json(DOCUMENT).unwrap();
    for batch in BATCHES {
        let checked = json(engine.edited_document(&before, &edits(batch)).ok());
        let unbuilt = json(engine.edited_unbuilt(&before, &edits(batch)).ok());
        assert_eq!(unbuilt, checked, "{batch}");
    }
    for (batch, _) in REFUSED {
        let expected = engine.edited_document(&before, &edits(batch)).unwrap_err();
        let error = engine.edited_unbuilt(&before, &edits(batch)).unwrap_err();
        assert_eq!(error, expected, "{batch}");
    }
    assert_eq!(json(engine.document()), json(render().document()));
}

#[test]
fn an_unbuilt_edit_takes_a_write_to_a_control_an_earlier_write_lists() {
    // The count gives the running melody the ninth degree the next edit writes.
    let piece = r#"{"version":"1.0.0","modules":[
        {"id":"tune","type":"melody","config":{"degrees":[0,2,4,5,7,9,11]}},
        {"id":"dac","type":"dac"}],"connections":[]}"#;
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(piece).unwrap();
    let before = Invention::from_json(piece).unwrap();
    let batch = edits(
        r#"[{"op":"set_control","module_id":"tune","key":"degree_count","value":9},
            {"op":"set_control","module_id":"tune","key":"degree.8","value":2}]"#,
    );
    let checked = engine.edited_document(&before, &batch).unwrap();
    let unbuilt = engine.edited_unbuilt(&before, &batch).unwrap();
    assert_eq!(json(Some(unbuilt)), json(Some(checked)));
}

#[test]
fn an_unbuilt_edit_gives_the_document_of_a_batch_whose_modules_do_not_build_yet() {
    // Each added or swapped module plays a recording this engine does not
    // have, so the checked edit refuses the first.
    let batch = edits(
        r#"[{"op":"add_module","id":"keys","module_type":"sample_player",
             "config":{"asset":"test.unbuilt.absent@^1:keys.wav"}},
            {"op":"connect","from":"keys","from_port":"audio_left","to":"mix","to_port":"audio.1"},
            {"op":"set_control","module_id":"keys","key":"loop","value":true},
            {"op":"swap_module","id":"osc","module_type":"sample_player",
             "config":{"asset":"test.unbuilt.absent@^1:osc.wav"}}]"#,
    );
    let engine = render();
    let before = Invention::from_json(DOCUMENT).unwrap();
    let refused = engine.edited_document(&before, &batch).unwrap_err();
    let blamed = refused.edit.map(|edit| (edit.index, edit.reason));
    assert_eq!(blamed, Some((0, EditFailureReason::InvalidConfig)));

    let edited = json(engine.edited_unbuilt(&before, &batch).ok());
    let module = |id: &str| {
        let modules = edited["modules"].as_array().unwrap();
        modules
            .iter()
            .find(|spec| spec["id"] == id)
            .unwrap()
            .clone()
    };
    let keys = serde_json::json!({"asset": "test.unbuilt.absent@^1:keys.wav", "loop": true});
    assert_eq!(module("keys")["config"], keys);
    assert_eq!(module("osc")["type"], "sample_player");
    // Wired as the batch says. On trust, the swapped module keeps the wire
    // from `audio`, an output a sample player lacks.
    let wires: Vec<String> = (edited["connections"].as_array().unwrap().iter())
        .map(|wire| format!("{}.{}", wire["from"], wire["from_port"]))
        .collect();
    let expected = [
        r#""osc"."audio""#,
        r#""mix"."audio_left""#,
        r#""keys"."audio_left""#,
    ];
    assert_eq!(wires, expected);
    // Beside a module on trust, one that builds is still the checked
    // edit's: noise has no `audio` output, so the oscillator's wire goes.
    let mixed = edits(
        r#"[{"op":"add_module","id":"keys","module_type":"sample_player",
             "config":{"asset":"test.unbuilt.absent@^1:keys.wav"}},
            {"op":"swap_module","id":"osc","module_type":"noise","config":{}}]"#,
    );
    let edited = json(engine.edited_unbuilt(&before, &mixed).ok());
    assert_eq!(edited["connections"].as_array().unwrap().len(), 1);
    assert_eq!(json(engine.document()), json(render().document()));
}

#[test]
fn an_unbuilt_edit_keeps_a_schedule_that_targets_a_module_on_trust() {
    let piece = r#"{"version":"1.0.0","modules":[
        {"id":"sched","type":"control_scheduler","config":{"schedule":"[]"}},
        {"id":"dac","type":"dac"}],"connections":[]}"#;
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(piece).unwrap();
    let before = Invention::from_json(piece).unwrap();
    let targets = |module: &str| {
        let schedule =
            format!(r#"[{{"at_step":0,"module":"{module}","control":"loop","value":1.0}}]"#);
        serde_json::json!({"op":"set_control","module_id":"sched","key":"schedule","value":schedule})
    };
    let batch = |edits: serde_json::Value| -> Vec<StructuralEdit> {
        serde_json::from_value(edits).unwrap()
    };
    // The scheduler cannot find a target that is not built: with the
    // target on trust, its schedule is left to the checked edit.
    let keys = serde_json::json!({"op":"add_module","id":"keys","module_type":"sample_player",
        "config":{"asset":"test.unbuilt.absent@^1:keys.wav"}});
    let edited = engine
        .edited_unbuilt(&before, &batch(serde_json::json!([keys, targets("keys")])))
        .unwrap();
    let sched = edited.modules.iter().find(|spec| spec.id == "sched");
    let schedule = sched.unwrap().config["schedule"].as_str().unwrap();
    assert!(schedule.contains(r#""module":"keys""#), "{schedule}");
    // With nothing on trust, a target that does not exist is refused as
    // the checked edit refuses it.
    let lost = batch(serde_json::json!([targets("nope")]));
    let expected = engine.edited_document(&before, &lost).unwrap_err();
    assert_eq!(engine.edited_unbuilt(&before, &lost).unwrap_err(), expected);
}

#[test]
fn an_unplanned_batch_leaves_presentation_and_structure_unreported() {
    let engine = render();
    let batch = edits(BATCHES[1]);
    let report = engine.apply_edits(&batch).unwrap();
    assert_eq!(report.batch.edit_count, 1);
    assert!(report.batch.added.is_empty() && report.batch.untouched == 0);
    let document = engine.document().unwrap();
    let pad = document
        .modules
        .iter()
        .find(|spec| spec.id == "pad")
        .unwrap();
    assert_eq!(pad.name, None);
    let moved = engine.apply_edits(&edits(BATCHES[9])).unwrap();
    assert_eq!(moved.batch.edit_count, 1);
    assert!(!engine
        .document()
        .unwrap()
        .layout
        .modules
        .contains_key("osc"));
}

#[test]
fn a_move_inside_a_development_the_piece_has_is_refused_whole() {
    let piece = r#"{"version":"1.0.0",
      "developments":[{"name":"voice","definition":{"version":"1.0.0",
        "modules":[{"id":"inner","type":"oscillator"}],"connections":[],
        "outputs":[{"name":"audio","from":"inner","from_port":"audio"}]}}],
      "modules":[{"id":"v","type":"voice"},{"id":"dac","type":"dac"}],
      "connections":[{"from":"v","from_port":"audio","to":"dac","to_port":"audio"}]}"#;
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(piece).unwrap();
    let batch = r#"[{"op":"move_modules","development":["voice"],"positions":{"inner":{"x":1.0,"y":2.0}}}]"#;
    let error = engine.apply_edits_planned(&edits(batch)).unwrap_err();
    let edit = error.edit.as_ref().expect("the edit to blame");
    assert_eq!(edit.reason, EditFailureReason::ReadOnlyDevelopment);
    assert!(
        error
            .message
            .contains("development 'voice' is never written here"),
        "{}",
        error.message
    );
}
