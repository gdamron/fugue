//! What a control scheduler builds from its config, and what it refuses.

use serde_json::json;

use super::*;
use crate::factory::ModuleFactory;
use crate::invention::load_warnings::collected;

/// The schedule the scheduler built from `config` holds, as its control
/// shows it.
fn schedule_of(config: serde_json::Value) -> Result<serde_json::Value, String> {
    let built = ControlSchedulerFactory.build(48_000, &config);
    let built = built.map_err(|error| error.to_string())?;
    let schedule = built.control_surface.unwrap().get_control("schedule")?;
    serde_json::from_str(schedule.as_string()?).map_err(|error| error.to_string())
}

#[test]
fn a_tempo_map_joins_the_schedule() {
    let entry = json!({ "at_step": 2, "module": "mixer", "control": "master", "value": 0.5 });
    let tempo_map =
        json!([{ "at_step": 0, "bpm": 60 }, { "at_step": 8, "bpm": 90, "ramp_steps": 4 }]);
    let config = json!({
        "schedule": [entry],
        "tempo_map": tempo_map,
        "tempo_scale": 2.0,
        "tempo_module": "metronome",
        "tempo_control": "tempo",
    });
    let tempo = |step: u32, value: f32| json!({ "at_step": step, "module": "metronome", "control": "tempo", "value": value });
    let mut glide = tempo(8, 180.0);
    glide["ramp_steps"] = 4.into();
    assert_eq!(
        schedule_of(config).unwrap(),
        json!([entry, tempo(0, 120.0), glide])
    );
}

#[test]
fn a_tempo_map_writes_the_clock_s_bpm_unless_told_otherwise() {
    let tempo_map = json!([{ "at_step": 0, "bpm": 60 }]);
    let clock = json!([{ "at_step": 0, "module": "clock", "control": "bpm", "value": 60.0 }]);
    assert_eq!(
        schedule_of(json!({ "tempo_map": tempo_map })).unwrap(),
        clock
    );

    let config = json!({ "tempo_map": tempo_map, "tempo_module": 3, "tempo_control": true });
    let (schedule, warnings) = collected(|| schedule_of(config).unwrap());
    assert_eq!(schedule, clock);
    let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("'tempo_module' expects text, got 3"));
    assert!(warnings[1].contains("'tempo_control' expects text, got true"));
}

#[test]
fn a_config_it_cannot_play_is_refused() {
    assert_eq!(schedule_of(json!({})).unwrap(), json!([]));
    for (config, reason) in [
        (json!({ "schedule": 5 }), "invalid schedule"),
        (json!({ "tempo_map": {} }), "invalid tempo_map"),
        (json!({ "tempo_scale": "fast" }), "'tempo_scale' expects"),
        (
            json!({ "tempo_map": [], "tempo_scale": 0 }),
            "must be a positive number",
        ),
        (
            json!({ "tempo_map": [{ "at_step": 0, "bpm": -1 }] }),
            "must be positive",
        ),
        (
            json!({ "tempo_map": [{ "at_step": 0, "bpm": 60, "ramp_steps": 0 }] }),
            "at least 1 step",
        ),
    ] {
        let refusal = schedule_of(config.clone()).unwrap_err();
        assert!(refusal.contains(reason), "{config}: {refusal}");
    }
}
