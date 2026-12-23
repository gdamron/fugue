//! What the offline render's tests share.

use super::RenderEngine;
use crate::invention::manual_backend::SAMPLE_RATE;
use crate::rpc::StructuralEdit;
use crate::Invention;

/// A batch of edits, from the JSON a host sends.
pub(super) fn edits(json: &str) -> Vec<StructuralEdit> {
    serde_json::from_str(json).unwrap()
}

/// A render with `document` loaded.
pub(super) fn loaded(document: &str) -> RenderEngine {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(document).unwrap();
    engine
}

/// The frequency `document` holds for `module_id`, if it has that module.
pub(super) fn recorded(document: Option<Invention>, module_id: &str) -> Option<f64> {
    let document = document.unwrap();
    let module = document.modules.iter().find(|m| m.id == module_id)?;
    module.config["frequency"].as_f64()
}

/// A clock at `bpm` stepping `fillers` empty schedulers and then `sched`,
/// playing `schedule`; the beat gate through the mixer is the only audio.
/// Past the drain's room, `sched` plays its schedule itself.
pub(super) fn scheduled(bpm: f32, fillers: usize, schedule: &str) -> String {
    let mut modules = vec![
        format!(r#"{{"id":"clock","type":"clock","config":{{"bpm":{bpm}}}}}"#),
        r#"{"id":"mix","type":"mixer","config":{"channel_count":1}}"#.to_string(),
    ];
    let mut connections = vec![
        r#"{"from":"clock","from_port":"beat","to":"mix","to_port":"audio.0"}"#.to_string(),
        r#"{"from":"mix","from_port":"audio_left","to":"dac","to_port":"audio_left"}"#.to_string(),
    ];
    let schedulers = (0..fillers)
        .map(|i| (format!("f{i}"), "[]"))
        .chain([("sched".into(), schedule)]);
    for (id, schedule) in schedulers {
        modules.push(format!(
            r#"{{"id":"{id}","type":"control_scheduler","config":{{"schedule":{schedule}}}}}"#
        ));
        connections.push(format!(
            r#"{{"from":"clock","from_port":"beat","to":"{id}","to_port":"clock"}}"#
        ));
    }
    modules.push(r#"{"id":"dac","type":"dac","config":{"soft_clip":false}}"#.to_string());
    format!(
        r#"{{"version":"1.0.0","modules":[{}],"connections":[{}]}}"#,
        modules.join(","),
        connections.join(",")
    )
}
