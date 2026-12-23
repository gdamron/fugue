//! A batch of `set_control` edits alone on an offline render is checked on
//! a view of the retained document and recorded in that document itself:
//! it leaves the document, the reply and every refusal as the check of the
//! whole document leaves them.

use serde_json::json;

use super::batch_writes::CheckedBatch;
use super::RenderEngine;
use crate::rpc::StructuralEdit;
use crate::ControlValue;

const DOCUMENT: &str = r#"{"version":"1.0.0","title":"Writes","modules":[
    {"id":"clock","type":"clock","config":{"bpm":120}},
    {"id":"osc","type":"oscillator","name":"Lead","config":{"waveform":"sine","frequency":220.0}},
    {"id":"mix","type":"mixer","config":{"channel_count":2,"levels":[0.5,0.5],"master":0.8}},
    {"id":"dac","type":"dac","config":{"soft_clip":false}}],
  "connections":[
    {"from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"},
    {"from":"mix","from_port":"audio_left","to":"dac","to_port":"audio"}]}"#;

fn loaded(document: &str) -> RenderEngine {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(document).unwrap();
    engine
}

fn edits(json: &str) -> Vec<StructuralEdit> {
    serde_json::from_str(json).unwrap()
}

#[test]
fn a_writes_only_batch_leaves_the_document_the_whole_check_makes() {
    let engine = loaded(DOCUMENT);
    let before = engine.document().unwrap();
    // Held at a limit, spelled as an option, written twice, and an event,
    // which the document does not author.
    let batch = edits(
        r#"[
        {"op":"set_control","module_id":"mix","key":"level.1","value":7.0},
        {"op":"set_control","module_id":"osc","key":"frequency","value":330},
        {"op":"set_control","module_id":"osc","key":"waveform","value":"Square"},
        {"op":"set_control","module_id":"clock","key":"reset","value":true},
        {"op":"set_control","module_id":"osc","key":"frequency","value":440},
        {"op":"set_control","module_id":"mix","key":"master","value":0.5}]"#,
    );
    let whole = engine.edited_document(&before, &batch).unwrap();
    let report = engine.apply_edits(&batch).unwrap();
    assert_eq!(engine.document().unwrap(), whole);
    let configs: Vec<_> = (report.configs.iter())
        .map(|written| (written.module_id.as_str(), written.config.clone()))
        .collect();
    let config = |id: &str| {
        let spec = whole.modules.iter().find(|spec| spec.id == id).unwrap();
        (spec.id.as_str(), spec.config.clone())
    };
    assert_eq!(configs, [config("mix"), config("osc"), config("clock")]);
    assert_eq!(config("osc").1["frequency"].as_f64(), Some(440.0));
    let live = engine.get_control("mix", "level.1").unwrap();
    assert_eq!(live, ControlValue::Number(2.0));
}

#[test]
fn a_refused_writes_only_batch_is_refused_as_the_whole_check_refuses_it() {
    let engine = loaded(DOCUMENT);
    let (before, epoch) = engine.document_with_epoch();
    let before = before.unwrap();
    for refused in [
        r#"{"op":"set_control","module_id":"nope","key":"frequency","value":1}"#,
        r#"{"op":"set_control","module_id":"osc","key":"nope","value":1}"#,
        r#"{"op":"set_control","module_id":"osc","key":"frequency","value":"loud"}"#,
        r#"{"op":"set_control","module_id":"osc","key":"frequency","value":"inf"}"#,
        r#"{"op":"set_control","module_id":"osc","key":"waveform","value":"hum"}"#,
    ] {
        let batch = edits(&format!(
            r#"[{{"op":"set_control","module_id":"mix","key":"master","value":0.25}},{refused}]"#
        ));
        let whole = engine.edited_document(&before, &batch).unwrap_err();
        let error = engine.apply_edits(&batch).unwrap_err();
        assert_eq!(error, whole, "{refused}");
        assert_eq!(error.edit.as_ref().map(|edit| edit.index), Some(1));
        // All or nothing: the write before it was not made either.
        assert_eq!(engine.document_with_epoch(), (Some(before.clone()), epoch));
        let master = engine.get_control("mix", "master").unwrap();
        assert_eq!(master, ControlValue::Number(0.8));
    }
}

#[test]
fn a_write_that_fails_when_made_keeps_what_the_document_held() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("kick.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&sample, spec).unwrap();
    for _ in 0..480 {
        writer.write_sample(i16::MAX / 2).unwrap();
    }
    writer.finalize().unwrap();
    let sample = sample.to_string_lossy().into_owned();
    let document = json!({"version":"1.0.0","modules":[
        {"id":"m","type":"sample_kit","config":{"samples":[{"key":36,"asset":sample}]}},
        {"id":"mix","type":"mixer","config":{"channel_count":1,"master":0.8}},
        {"id":"dac","type":"dac","config":{"soft_clip":false}}],
      "connections":[]});
    let engine = loaded(&document.to_string());
    let batch = edits(
        r#"[{"op":"set_control","module_id":"mix","key":"master","value":0.4},
            {"op":"set_control","module_id":"m","key":"asset.0","value":"/no/such/sample.wav"}]"#,
    );
    let report = engine.apply_edits(&batch).unwrap();
    let failed: Vec<_> = (report.batch.controls_failed.iter())
        .map(|failed| (failed.edit_index, failed.key.as_str()))
        .collect();
    assert_eq!(failed, [(1, "asset.0")]);
    let held = engine.document().unwrap();
    let config = |id: &str| {
        let spec = held.modules.iter().find(|spec| spec.id == id).unwrap();
        spec.config.clone()
    };
    assert_eq!(config("m")["samples"][0]["asset"], json!(sample));
    assert_eq!(config("mix")["master"], json!(0.4));
}

#[test]
fn only_an_unplanned_batch_of_writes_alone_is_checked_on_a_view() {
    let engine = loaded(DOCUMENT);
    let writes = edits(r#"[{"op":"set_control","module_id":"mix","key":"master","value":0.5}]"#);
    let checked = engine.checked_batch(&writes, false).unwrap().unwrap();
    let CheckedBatch::Writes { before: view, .. } = checked else {
        panic!("checked on the whole document");
    };
    let configs: Vec<_> = (view.modules.iter())
        .map(|spec| (spec.id.as_str(), spec.config.is_null()))
        .collect();
    let unwritten = [
        ("clock", true),
        ("osc", true),
        ("mix", false),
        ("dac", true),
    ];
    assert_eq!(configs, unwritten);
    assert!(view.connections.is_empty());
    // Planned, or mixed with an edit that changes the graph: the whole document.
    let planned = engine.checked_batch(&writes, true).unwrap().unwrap();
    assert!(matches!(planned, CheckedBatch::Whole(_)));
    let mixed = edits(
        r#"[{"op":"set_control","module_id":"mix","key":"master","value":0.5},
            {"op":"disconnect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"}]"#,
    );
    let mixed = engine.checked_batch(&mixed, false).unwrap().unwrap();
    let CheckedBatch::Whole(candidate) = mixed else {
        panic!("checked on a view");
    };
    assert_eq!(candidate.document.modules[1].config["frequency"], 220.0);
}
