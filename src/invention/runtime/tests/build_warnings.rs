//! What building a module sets aside (a starting value its development's
//! control refuses) comes back from every live edit that builds one, not
//! only from a load or a reload.

use super::*;
use crate::invention::manual_backend::{start_manual, Pump};
use crate::rpc::{EditWhen, StructuralEdit};
use crate::RenderEngine;

/// `lead`, an instance of a development exposing a whole-number root note.
const DOCUMENT: &str = r#"{
    "version": "1.0.0",
    "developments": [{ "name": "seq", "definition": {
        "version": "1.0.0",
        "modules": [{ "id": "s", "type": "step_sequencer" }],
        "connections": [],
        "outputs": [{ "name": "gate", "from": "s", "from_port": "gate" }],
        "controls": [{ "name": "note", "module": "s", "control": "root_note" }]
    } }],
    "modules": [
        { "id": "lead", "type": "seq", "config": { "note": 60 } },
        { "id": "dac", "type": "dac" }
    ],
    "connections": [{ "from": "lead", "from_port": "gate", "to": "dac", "to_port": "audio" }]
}"#;

fn start() -> (RunningInvention, Pump) {
    let invention = Invention::from_json(DOCUMENT).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(invention).unwrap();
    start_manual(runtime)
}

/// A config whose note is not a whole number, which the control refuses.
fn refused() -> serde_json::Value {
    serde_json::json!({ "note": 60.5 })
}

/// Asserts `warnings` holds the one about the note of module `id`.
fn assert_names_the_note(warnings: &[String], id: &str) {
    let [warning] = warnings else {
        panic!("one warning expected: {warnings:?}");
    };
    let named = format!("module '{id}': development 'seq' control 'note'");
    assert!(warning.starts_with(&named), "{warning}");
}

#[test]
fn an_added_or_swapped_module_returns_what_its_build_set_aside() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let (running, pump) = start();
    let added = running.add_module("bass", "seq", &refused()).unwrap();
    assert_names_the_note(added.warnings(), "bass");
    let swapped = running
        .swap_module("lead", "seq", &refused(), true)
        .unwrap();
    assert_names_the_note(swapped.warnings(), "lead");

    let fine = serde_json::json!({ "note": 62 });
    let swapped = running.swap_module("lead", "seq", &fine, true).unwrap();
    assert!(swapped.warnings().is_empty(), "{:?}", swapped.warnings());

    let when = EditWhen::AfterSamples { samples: 10 };
    let queued = running.swap_module_at("lead", "seq", &refused(), true, &when, None);
    pump.render(4);
    let landed = running.request_handles(&queued.unwrap().id).unwrap();
    assert_names_the_note(landed.warnings(), "lead");
}

#[test]
fn an_edit_batch_reports_what_its_builds_set_aside() {
    let _ungoverned = crate::pkg::lock::ungoverned_here();
    let batch = [StructuralEdit::AddModule {
        id: "bass".into(),
        module_type: "seq".into(),
        name: None,
        config: refused(),
    }];
    let (mut running, _pump) = start();
    let report = running.apply_edits(&batch).unwrap();
    assert_names_the_note(&report.warnings, "bass");

    let mut engine = RenderEngine::new(48_000);
    engine.load_json(DOCUMENT).unwrap();
    let report = engine.apply_edits(&batch).unwrap();
    assert_names_the_note(&report.batch.warnings, "bass");
}
