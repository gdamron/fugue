//! An offline render's edit batch refuses a bad edit as the daemon's
//! `ApplyEdits` does: the same edit index, op, reason and message, so an
//! agent reads one refusal whichever engine plays the piece.

use super::*;
use crate::invention::render::RenderEngine;
use crate::rpc::{EditFailure, EditFailureReason, RpcError, StructuralEdit, MODULE_ERROR_BYTES};

mod refused;

use refused::REFUSED;

/// A sine through a mixer to the dac.
const DOCUMENT: &str = r#"{"version":"1.0.0","modules":[
    {"id":"osc","type":"oscillator","config":{"waveform":"sine","frequency":220.0}},
    {"id":"mix","type":"mixer","config":{"channel_count":2,"levels":[0.5,0.5]}},
    {"id":"dac","type":"dac","config":{"soft_clip":false}}],
  "connections":[
    {"from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"},
    {"from":"mix","from_port":"audio_left","to":"dac","to_port":"audio"}]}"#;

/// `document` playing live, and loaded in an offline render.
fn both(document: &str) -> (RunningInvention, RenderEngine) {
    let invention = Invention::from_json(document).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(invention).unwrap();
    let running = runtime
        .start_with_backend(TickBackend::new(48_000))
        .unwrap();
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(document).unwrap();
    (running, engine)
}

/// Refuses `batch` live, offline and offline planned, each alike and with
/// nothing changed, and returns the refusal.
fn refused_alike(
    (running, engine): (&mut RunningInvention, &RenderEngine),
    batch: &str,
) -> RpcError {
    let edits: Vec<StructuralEdit> = serde_json::from_str(batch).unwrap();
    let (live_before, offline_before) = (running.document(), engine.document());
    let live = running.apply_edits(&edits).unwrap_err();
    // Unplanned, a batch without writes is checked as its change is made;
    // planned, on the document first.
    assert_eq!(engine.apply_edits(&edits).unwrap_err(), live, "{batch}");
    let planned = engine.apply_edits_planned(&edits).unwrap_err();
    assert_eq!(planned, live, "{batch}");
    assert_eq!(running.document(), live_before, "{batch}");
    assert_eq!(engine.document(), offline_before, "{batch}");
    live
}

#[test]
fn both_engines_refuse_a_bad_edit_alike() {
    let (mut running, engine) = both(DOCUMENT);
    for (batch, index, reason, words) in REFUSED {
        let error = refused_alike((&mut running, &engine), batch);
        let edits: Vec<StructuralEdit> = serde_json::from_str(batch).unwrap();
        let blamed = EditFailure::new(*index, edits[*index].op(), *reason, *words);
        assert_eq!(error, RpcError::invalid_edit(blamed), "{batch}");
    }
}

#[test]
fn both_engines_cut_a_long_reason_alike() {
    let waveform = "é".repeat(MODULE_ERROR_BYTES);
    let batch = format!(
        r#"[{{"op":"add_module","id":"x","module_type":"oscillator",
            "config":{{"waveform":"{waveform}"}}}}]"#
    );
    let (mut running, engine) = both(DOCUMENT);
    let error = refused_alike((&mut running, &engine), &batch);
    let edit = error.edit.expect("the edit to blame");
    assert_eq!(
        (edit.index, edit.reason),
        (0, EditFailureReason::InvalidConfig)
    );
    let words = edit
        .message
        .strip_prefix("module 'x' of type 'oscillator' refused the config: ");
    let cut = words.and_then(|words| words.strip_suffix('…')).unwrap();
    assert!((MODULE_ERROR_BYTES - 1..=MODULE_ERROR_BYTES).contains(&cut.len()));
}

/// Batches both engines take, one for each structural edit and one of all.
const ACCEPTED: &[&str] = &[
    r#"[{"op":"add_module","id":"x","module_type":"lfo","config":{"rate":2.0}}]"#,
    r#"[{"op":"remove_module","id":"osc"}]"#,
    r#"[{"op":"connect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
    r#"[{"op":"disconnect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"}]"#,
    r#"[{"op":"swap_module","id":"osc","module_type":"noise"}]"#,
    r#"[{"op":"add_module","id":"x","module_type":"oscillator"},
        {"op":"connect","from":"x","from_port":"audio","to":"mix","to_port":"audio.1"},
        {"op":"disconnect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"},
        {"op":"swap_module","id":"x","module_type":"noise"},
        {"op":"remove_module","id":"osc"}]"#,
];

#[test]
fn both_engines_leave_the_same_document_after_a_batch() {
    for batch in ACCEPTED {
        let edits: Vec<StructuralEdit> = serde_json::from_str(batch).unwrap();
        let (mut running, engine) = both(DOCUMENT);
        let before = running.document();
        running.apply_edits(&edits).unwrap();
        engine.apply_edits(&edits).unwrap();
        let (_, planned) = both(DOCUMENT);
        planned.apply_edits_planned(&edits).unwrap();
        let live = running.document();
        assert_ne!(live, before, "{batch}");
        assert_eq!(engine.document(), live, "{batch}");
        assert_eq!(planned.document(), live, "{batch}");
    }
}

/// A schedule targeting a module that is not there, which the daemon finds
/// building the edited invention and an offline render installing it.
const UNRESOLVED: &str = r#"[{"op":"add_module","id":"sched","module_type":"control_scheduler",
    "config":{"schedule":[{"at_step":1,"module":"nobody","control":"frequency","value":330.0}]}}]"#;

/// The same, for a schedule targeting a module the batch removes.
const TARGET_REMOVED: &str = r#"[{"op":"add_module","id":"sched","module_type":"control_scheduler",
    "config":{"schedule":[{"at_step":1,"module":"osc","control":"frequency","value":330.0}]}},
    {"op":"remove_module","id":"osc"}]"#;

/// The same, for a schedule targeting a control the swapped-in type lacks.
const TARGET_SWAPPED: &str = r#"[{"op":"add_module","id":"sched","module_type":"control_scheduler",
    "config":{"schedule":[{"at_step":1,"module":"osc","control":"frequency","value":330.0}]}},
    {"op":"swap_module","id":"osc","module_type":"noise"}]"#;

#[test]
fn both_engines_refuse_a_batch_leaving_a_schedule_unresolved_alike() {
    let (mut running, mut engine) = both(DOCUMENT);
    let refuse = |batch: &str, running: &mut RunningInvention, engine: &mut RenderEngine| {
        let edits: Vec<StructuralEdit> = serde_json::from_str(batch).unwrap();
        let live = running.apply_edits(&edits).unwrap_err();
        let offline = engine.apply_edits(&edits).unwrap_err();
        assert!(live.edit.is_none() && offline.edit.is_none(), "{batch}");
        assert_eq!(offline.code, live.code, "{batch}");
        (live.message, offline.message)
    };
    let (live, offline) = refuse(UNRESOLVED, &mut running, &mut engine);
    assert_eq!(offline, live);
    let (live, offline) = refuse(TARGET_SWAPPED, &mut running, &mut engine);
    for message in [&live, &offline] {
        assert!(
            message.contains("'sched'") && message.contains("frequency"),
            "{message}"
        );
    }
    let (live, offline) = refuse(TARGET_REMOVED, &mut running, &mut engine);
    // The same scheduler and reason, with the advice an offline change adds.
    let reason = "control_scheduler 'sched': schedule entry at step 1: unknown module 'osc'";
    assert!(live.contains(reason), "{live}");
    assert!(
        offline.contains("'sched'") && offline.contains("unknown module 'osc'"),
        "{offline}"
    );
}

/// Batches with swaps, each committed by both engines.
const SWAPS: &[&str] = &[
    r#"[{"op":"swap_module","id":"osc","module_type":"lfo","config":{"rate":4.0}}]"#,
    r#"[{"op":"swap_module","id":"mix","module_type":"vca"},
        {"op":"swap_module","id":"osc","module_type":"noise"}]"#,
    r#"[{"op":"set_control","module_id":"osc","key":"frequency","value":330.0},
        {"op":"swap_module","id":"osc","module_type":"oscillator","config":{"waveform":"square"}},
        {"op":"set_control","module_id":"osc","key":"frequency","value":110.0}]"#,
    r#"[{"op":"add_module","id":"x","module_type":"oscillator"},
        {"op":"connect","from":"x","from_port":"audio","to":"mix","to_port":"audio.1"},
        {"op":"swap_module","id":"x","module_type":"lfo"}]"#,
];

/// DOCUMENT with the oscillator named and placed, and a main clock.
fn presented() -> String {
    DOCUMENT
        .replace(
            r#"{"id":"osc","type":"oscillator","#,
            r#"{"id":"clock","type":"clock","config":{"bpm":120.0}},
    {"id":"osc","type":"oscillator","name":"Lead","#,
        )
        .replace(
            r#""connections":["#,
            r#""main_clock":"clock","layout":{"modules":{"osc":{"x":10,"y":20}}},"connections":["#,
        )
}

#[test]
fn both_engines_report_a_swap_alike_and_leave_the_same_document() {
    let presented = presented();
    let main_clock = r#"[{"op":"swap_module","id":"clock","module_type":"lfo"}]"#;
    let batches = (SWAPS.iter()).map(|batch| (*batch, false));
    for (batch, swaps_clock) in batches.chain([(main_clock, true)]) {
        let (mut running, engine) = both(&presented);
        let edits: Vec<StructuralEdit> = serde_json::from_str(batch).unwrap();
        let live = running.apply_edits(&edits).unwrap();
        let offline = engine.apply_edits(&edits).unwrap();
        assert!(!live.swapped.is_empty(), "{batch}");
        assert_eq!(offline.batch.swapped, live.swapped, "{batch}");
        let document = running.document().unwrap();
        assert_eq!(engine.document(), Some(document.clone()), "{batch}");
        let osc = document
            .modules
            .iter()
            .find(|spec| spec.id == "osc")
            .unwrap();
        assert_eq!(osc.name.as_deref(), Some("Lead"), "{batch}");
        assert!(document.layout.modules.contains_key("osc"), "{batch}");
        assert_eq!(document.main_clock.is_none(), swaps_clock, "{batch}");
    }
}

fn rendered(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    engine.render_interleaved(&mut out).unwrap();
    out
}

#[test]
fn an_offline_swap_renders_sample_identical_to_replacing_the_module() {
    let swaps = [
        ("lfo", serde_json::json!({ "rate": 4.0 })),
        (
            "oscillator",
            serde_json::json!({ "waveform": "square", "frequency": 110.0 }),
        ),
        ("noise", serde_json::json!({})),
    ];
    for (module_type, config) in swaps {
        let (mut batch, mut replaced) = (RenderEngine::new(48_000), RenderEngine::new(48_000));
        batch.load_json(DOCUMENT).unwrap();
        replaced.load_json(DOCUMENT).unwrap();
        assert_eq!(rendered(&mut batch, 1000), rendered(&mut replaced, 1000));

        let edit = StructuralEdit::SwapModule {
            id: "osc".into(),
            module_type: module_type.into(),
            config: config.clone(),
        };
        batch.apply_edits(&[edit]).unwrap();
        replaced.add_module("osc", module_type, &config).unwrap();
        let out = rendered(&mut batch, 4000);
        assert_eq!(out, rendered(&mut replaced, 4000), "{module_type}");
        assert_eq!(batch.document(), replaced.document(), "{module_type}");
    }
}
