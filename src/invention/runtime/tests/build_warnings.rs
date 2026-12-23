//! What building a module sets aside (a starting value its development's
//! control refuses) comes back from every live edit that builds one, not
//! only from a load or a reload; and a reload reports it for a module it
//! keeps playing, which it does not build.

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

/// `lead` at `note`, and a code module `script` switched `enabled`.
fn scripted(enabled: serde_json::Value, note: f32) -> Invention {
    let mut document: serde_json::Value = serde_json::from_str(DOCUMENT).unwrap();
    document["modules"][0]["config"]["note"] = note.into();
    let script = serde_json::json!({
        "id": "script", "type": "code", "config": { "enabled": enabled }
    });
    document["modules"].as_array_mut().unwrap().push(script);
    Invention::from_json(&document.to_string()).unwrap()
}

#[test]
fn a_reload_reports_once_what_it_set_aside_of_a_module_it_keeps() {
    let playing = || scripted(true.into(), 60.0);
    let edited = |note| scripted("false".into(), note);
    let (cold, _) = InventionBuilder::new(48_000).build(edited(60.0)).unwrap();
    let said = cold.load_warnings();
    let [warning] = &said[..] else {
        panic!("one warning expected: {said:?}");
    };
    assert!(warning.starts_with("module 'script':"), "{warning}");

    let (runtime, _) = InventionBuilder::new(48_000).build(playing()).unwrap();
    let (mut running, _pump) = start_manual(runtime);
    let report = running.reload(edited(60.0)).unwrap();
    assert_eq!(report.controls_updated, ["script.enabled"]);
    assert_eq!(report.warnings, said);
    // Left alone by the next reload, it says nothing more.
    let report = running.reload(edited(62.0)).unwrap();
    assert_eq!(report.controls_updated, ["lead.note"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    // Rebuilt, its live build says it, and the check does not again.
    let mut rebuilt = edited(62.0);
    rebuilt.modules[2].config["script"] = "let x = 1;".into();
    let report = running.reload(rebuilt).unwrap();
    assert_eq!(report.swapped, ["script"]);
    assert_eq!(report.warnings, said);

    // A render says it too, as does one making the same change.
    let [mut planning, mut following] = [(); 2].map(|()| {
        let mut engine = RenderEngine::new(48_000);
        engine.load_invention(playing()).unwrap();
        engine
    });
    let reloaded = planning.reload(edited(60.0)).unwrap();
    assert_eq!(reloaded.report.warnings, said);
    let report = following.apply_reload(reloaded.change).unwrap();
    assert_eq!(report.warnings, said);
}

#[test]
fn a_module_a_timed_reload_rebuilds_leaves_its_warning_to_its_build() {
    let plan = |rate: Option<f32>| {
        let mut playing = scripted(true.into(), 60.0);
        if let Some(rate) = rate {
            playing.modules[2].config["tick_rate"] = rate.into();
        }
        let mut engine = RenderEngine::new(48_000);
        engine.load_invention(playing).unwrap();
        engine.plan_reload(scripted("false".into(), 60.0)).unwrap()
    };
    // Kept, no build says it.
    let kept = plan(None);
    assert!(kept.swapped.is_empty(), "{:?}", kept.swapped);
    assert_eq!(kept.unplaced.len(), 1, "{:?}", kept.unplaced);
    // A script's controls cannot be timed, so removing a key rebuilds it.
    let rebuilt = plan(Some(5.0));
    let [script] = &rebuilt.swapped[..] else {
        panic!("one module rebuilt: {:?}", rebuilt.swapped);
    };
    assert_eq!(script.id, "script");
    assert!(rebuilt.unplaced.is_empty(), "{:?}", rebuilt.unplaced);
}
