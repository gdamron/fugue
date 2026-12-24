//! Batches over modules whose config and controls differ in shape, or whose
//! build reaches past the graph: recording sinks, schedulers, asset-backed
//! configs and nested developments.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;

use super::{
    add, base_with, doc, number, remove, set, silent_wav, start, start_pumped, start_with, text,
    BASE,
};
use crate::alloc_counter::allocator_events;
use crate::invention::runtime::RunningInvention;
use crate::rpc::RpcErrorCode;
use crate::{Invention, ModuleBuildResult, ModuleFactory, ModuleRegistry};

/// A stand-in recorder counting its real builds, as opposed to those only
/// checking or listing it, which must not open a recorder's file.
#[derive(Clone, Default)]
struct Recorder(Arc<AtomicUsize>);

impl Recorder {
    fn builds(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl ModuleFactory for Recorder {
    fn type_id(&self) -> &'static str {
        "recorder"
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        self.build_for_inspection(sample_rate, config)
    }

    fn build_for_inspection(
        &self,
        sample_rate: u32,
        _config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        ModuleRegistry::default().build("vca", sample_rate, &json!({}))
    }
}

#[test]
fn a_batch_builds_a_recorder_for_real_only_as_it_commits_one() {
    let recorder = Recorder::default();
    let mut registry = ModuleRegistry::default();
    registry.register(recorder.clone());
    let (mut running, _pump) = start_with(
        registry,
        &base_with(r#"{ "id": "rec", "type": "recorder" }"#),
    );
    assert_eq!(recorder.builds(), 1);

    running
        .apply_edits(&[add("extra", "oscillator", json!({}))])
        .expect("the batch commits");
    assert_eq!(recorder.builds(), 1, "the one running plays on");

    running
        .apply_edits(&[add("rec2", "recorder", json!({})), remove("no_such_module")])
        .expect_err("the second edit fails");
    assert_eq!(recorder.builds(), 1, "a refused batch builds none");

    running
        .apply_edits(&[add("rec2", "recorder", json!({}))])
        .expect("the batch commits");
    assert_eq!(recorder.builds(), 2);
}

#[test]
fn a_control_written_to_an_added_module_is_made_through_its_setter() {
    // An oscillator's `waveform` is both its config key and its control.
    let (mut running, pump) = start(BASE);
    let report = running
        .apply_edits(&[
            add("lead", "oscillator", json!({ "frequency": 220.0 })),
            set("lead", "waveform", text("square")),
        ])
        .expect("the batch commits");
    assert!(report.controls_failed.is_empty());
    assert_eq!(
        running.get_control("lead", "waveform").unwrap(),
        text("square")
    );
    pump.render(1);
    assert_eq!(
        running.get_control("lead", "waveform").unwrap(),
        text("square")
    );
}

#[test]
fn a_control_written_to_a_replaced_module_is_made_through_its_setter() {
    let (mut running, _pump) = start(BASE);
    running
        .apply_edits(&[
            remove("spare"),
            add("spare", "oscillator", json!({ "frequency": 330.0 })),
            set("spare", "waveform", text("sawtooth")),
        ])
        .expect("the batch commits");
    assert_eq!(
        running.get_control("spare", "waveform").unwrap(),
        text("sawtooth")
    );
}

const TARGETS_OSC1: &str =
    r#"[{ "at_step": 0, "module": "osc1", "control": "frequency", "value": 220.0 }]"#;

#[test]
fn a_scheduler_added_in_a_batch_takes_a_schedule_written_in_it() {
    let (mut running, _pump) = start(BASE);
    running
        .apply_edits(&[
            add("auto", "control_scheduler", json!({})),
            set("auto", "schedule", text(TARGETS_OSC1)),
        ])
        .expect("the batch commits");
    let schedule = running.get_control("auto", "schedule").unwrap();
    assert!(
        schedule.as_string().unwrap().contains("osc1"),
        "{schedule:?}"
    );

    // One targeting a module nothing has is still refused at its edit.
    let error = running
        .apply_edits(&[
            add("auto2", "control_scheduler", json!({})),
            set(
                "auto2",
                "schedule",
                text(r#"[{ "at_step": 0, "module": "ghost", "control": "x", "value": 1.0 }]"#),
            ),
        ])
        .expect_err("the target does not exist");
    assert_eq!(error.code, RpcErrorCode::InvalidEdit);
}

#[test]
fn a_scheduler_added_with_its_schedule_starts_without_allocating() {
    // The schedule is the scheduler's when it is prepared, so the audio
    // thread has nothing new to adopt after the swap.
    let (mut running, pump) = start(BASE);
    pump.render(2);
    running
        .apply_edits(&[
            add("auto", "control_scheduler", json!({})),
            set("auto", "schedule", text(TARGETS_OSC1)),
        ])
        .expect("the batch commits");
    for block in 0..2 {
        let ((), allocs, frees) = allocator_events(|| pump.block());
        assert_eq!((allocs, frees), (0, 0), "block {block}");
    }
    let schedule = running.get_control("auto", "schedule").unwrap();
    assert!(
        schedule.as_string().unwrap().contains("osc1"),
        "{schedule:?}"
    );
}

#[test]
fn a_schedule_written_to_a_running_scheduler_commits() {
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "auto".into(),
        module_type: "control_scheduler".into(),
        name: None,
        config: json!({ "schedule": [] }),
    });
    let (mut running, _pump) = start_pumped(document);

    for schedule in [TARGETS_OSC1, "[]"] {
        let report = running
            .apply_edits(&[set("auto", "schedule", text(schedule))])
            .expect("the batch commits");
        assert!(report.rebuilt.is_empty());
        assert!(report.controls_failed.is_empty());
    }
    assert_eq!(running.get_control("auto", "schedule").unwrap(), text("[]"));
}

#[test]
fn an_added_module_resolves_its_assets_against_the_running_document() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("automation.json"), TARGETS_OSC1).unwrap();
    let mut document = doc(BASE);
    document.assets.insert(
        "automation".into(),
        crate::invention::format::AssetSpec {
            path: "automation.json".into(),
        },
    );
    let root = dir.path().join("root.json");
    std::fs::write(&root, document.to_json().unwrap()).unwrap();
    let (mut running, _pump) = start_pumped(Invention::from_file(&root.to_string_lossy()).unwrap());

    running
        .apply_edits(&[add(
            "auto",
            "control_scheduler",
            json!({ "schedule": { "$asset": "automation" } }),
        )])
        .expect("the batch commits");
    let schedule = running.get_control("auto", "schedule").unwrap();
    assert!(
        schedule.as_string().unwrap().contains("osc1"),
        "{schedule:?}"
    );
    // The document keeps the reference as authored.
    let authored = running.document().unwrap();
    let spec = authored.modules.iter().find(|spec| spec.id == "auto");
    assert_eq!(
        spec.unwrap().config,
        json!({ "schedule": { "$asset": "automation" } })
    );
}

#[test]
fn a_batch_checks_nested_developments_as_loaded_not_as_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("inner.json");
    std::fs::write(
        &inner,
        json!({
            "version": "1.0.0",
            "modules": [{ "id": "osc", "type": "oscillator" }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }]
        })
        .to_string(),
    )
    .unwrap();
    let document: Invention = serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{
            "name": "outer_voice",
            "definition": {
                "version": "1.0.0",
                "developments": [{ "name": "inner_voice", "path": inner }],
                "modules": [{ "id": "voice", "type": "inner_voice" }],
                "connections": [],
                "outputs": [{ "name": "audio", "from": "voice", "from_port": "audio" }]
            }
        }],
        "modules": [
            { "id": "pad", "type": "outer_voice" },
            { "id": "spare", "type": "oscillator" },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [{ "from": "pad", "from_port": "audio", "to": "dac", "to_port": "audio" }]
    }))
    .unwrap();
    let (mut running, _pump) = start_pumped(document);
    std::fs::remove_file(&inner).unwrap();

    running
        .apply_edits(&[set("spare", "frequency", number(5.0))])
        .expect("the batch commits");
    // A new instance builds from the definitions loaded with the document.
    running
        .apply_edits(&[add("pad2", "outer_voice", serde_json::Value::Null)])
        .expect("the batch commits");
}

#[test]
fn every_schedule_a_batch_writes_is_checked_against_the_graph() {
    // An earlier schedule naming a module that does not exist is refused at
    // its edit, though a later one overwrites it.
    let ghost = r#"[{ "at_step": 0, "module": "ghost", "control": "x", "value": 1.0 }]"#;
    let (mut running, _pump) = start(BASE);
    let error = running
        .apply_edits(&[
            add("auto", "control_scheduler", json!({})),
            set("auto", "schedule", text(ghost)),
            set("auto", "schedule", text("[]")),
        ])
        .expect_err("the first schedule's target does not exist");
    assert_eq!(error.code, RpcErrorCode::InvalidEdit);
    assert_eq!(error.edit.as_ref().unwrap().index, 1);
}

#[test]
fn a_sample_that_does_not_load_is_reported_when_written_and_the_batch_commits() {
    // What is left to the write itself, not to the module's rules, fails
    // when the write is made, as for a standalone write.
    let dir = tempfile::tempdir().unwrap();
    let sample = silent_wav(&dir, "kick.wav");
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "kit".into(),
        module_type: "sample_kit".into(),
        name: None,
        config: json!({ "samples": [{ "key": "kick", "asset": sample }] }),
    });
    let (mut running, pump) = start_pumped(document);
    let report = running
        .apply_edits(&[
            set("osc1", "frequency", number(220.0)),
            set("kit", "asset.0", text("/no/such/sample.wav")),
        ])
        .expect("the batch commits");
    assert_eq!(report.controls_failed.len(), 1, "{report:?}");
    assert_eq!(report.controls_failed[0].edit_index, 1);
    pump.block();
    assert_eq!(
        running.get_control("osc1", "frequency").unwrap(),
        number(220.0)
    );
}

#[test]
fn a_schedule_targeting_its_own_scheduler_is_refused_though_overwritten() {
    let own = r#"[{ "at_step": 0, "module": "auto", "control": "step", "value": 1.0 }]"#;
    let (mut running, _pump) = start(BASE);
    let error = running
        .apply_edits(&[
            add("auto", "control_scheduler", json!({})),
            set("auto", "schedule", text(own)),
            set("auto", "schedule", text("[]")),
        ])
        .expect_err("a scheduler cannot target itself");
    assert_eq!(error.code, RpcErrorCode::InvalidEdit);
    assert_eq!(error.edit.as_ref().unwrap().index, 1);
}

#[test]
fn a_sample_can_be_replaced_when_the_one_it_loaded_no_longer_builds() {
    // The running module's authored config no longer builds (as when the
    // package its sample came from has been removed since it loaded); its
    // write is checked on the running module instead.
    let dir = tempfile::tempdir().unwrap();
    let old = silent_wav(&dir, "old.wav");
    let new = silent_wav(&dir, "new.wav");
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "smp".into(),
        module_type: "sample_player".into(),
        name: None,
        config: json!({ "asset": old }),
    });
    let (mut running, _pump) = start_pumped(document);
    running.state.lock().unwrap().document_write_control(
        "smp",
        "asset",
        &text(&dir.path().join("gone.wav").to_string_lossy()),
    );

    let report = running
        .apply_edits(&[set("smp", "asset", text(&new.to_string_lossy()))])
        .expect("the new sample is valid");
    assert!(report.controls_failed.is_empty(), "{report:?}");
}

#[test]
fn an_added_module_recovers_from_an_overwritten_sample_failure() {
    let dir = tempfile::tempdir().unwrap();
    let kick = silent_wav(&dir, "kick.wav");
    let snare = silent_wav(&dir, "snare.wav");
    let (mut running, _pump) = start(BASE);
    let report = running
        .apply_edits(&[
            add(
                "kit",
                "sample_kit",
                json!({ "samples": [{ "key": "kick", "asset": kick }] }),
            ),
            set("kit", "asset.0", text("/no/such/sample.wav")),
            set("kit", "asset.0", text(&snare.to_string_lossy())),
        ])
        .expect("the last write loads");
    assert!(report.controls_failed.is_empty(), "{report:?}");
    assert_eq!(
        running.get_control("kit", "asset.0").unwrap(),
        text(&snare.to_string_lossy())
    );
}
#[test]
fn a_batch_clamps_a_step_sequencers_whole_numbers_and_refuses_fractions() {
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "seq".into(),
        module_type: "step_sequencer".into(),
        name: None,
        config: json!({}),
    });
    let (mut running, pump) = start_pumped(document);
    running
        .apply_edits(&[
            set("seq", "root_note", number(200.0)),
            set("seq", "step_count", number(0.0)),
            add("seq2", "step_sequencer", json!({})),
            set("seq2", "step_count", number(99.0)),
        ])
        .expect("the batch commits");
    pump.block();
    let read =
        |running: &RunningInvention, id: &str, key: &str| running.get_control(id, key).unwrap();
    assert_eq!(read(&running, "seq", "root_note"), number(127.0));
    assert_eq!(read(&running, "seq", "step_count"), number(1.0));
    assert_eq!(read(&running, "seq2", "step_count"), number(64.0));

    let refused = running
        .apply_edits(&[
            set("seq", "root_note", number(60.0)),
            set("seq", "step_count", number(2.5)),
        ])
        .expect_err("a step count is whole");
    assert_eq!(refused.code, RpcErrorCode::InvalidEdit);
    assert_eq!(refused.edit.unwrap().index, 1);
    pump.block();
    // Nothing applied.
    assert_eq!(read(&running, "seq", "root_note"), number(127.0));
}

#[test]
fn a_batch_removes_and_adds_again_a_module_wired_to_one_it_does_not_name() {
    let (mut running, _pump) = start(BASE);
    let report = running
        .apply_edits(&[
            remove("osc1"),
            add("osc1", "oscillator", json!({ "frequency": 220.0 })),
        ])
        .expect("the wire to the dac goes with the module removed");
    assert_eq!(report.rebuilt, ["osc1"]);
    assert_eq!(report.connections_removed, 1);
    assert_eq!(running.document().unwrap().connections.len(), 1);
}
