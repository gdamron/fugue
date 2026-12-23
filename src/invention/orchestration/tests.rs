use super::OrchestrationRuntime;
use crate::{ControlValue, ControlWrite, RenderEngine};

fn engine() -> RenderEngine {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "frequency": 440.0 } },
                { "id": "vca", "type": "vca", "config": { "level": 1.0 } }
            ],
            "connections": []
        }"#,
        )
        .unwrap();
    engine
}

/// What the retained document holds for `key` of the module at `index`.
fn authored(engine: &RenderEngine, index: usize, key: &str) -> serde_json::Value {
    engine.document().unwrap().modules[index].config[key].clone()
}

#[test]
fn a_stringified_number_is_played_and_recorded_as_a_number() {
    let engine = engine();
    let written = ControlValue::String("0.5".to_string());
    OrchestrationRuntime::set_control(&engine, "vca", "level", written).unwrap();

    let level = engine.get_control("vca", "level").unwrap();
    assert_eq!(level, ControlValue::Number(0.5));
    assert_eq!(authored(&engine, 1, "level"), 0.5);
}

#[test]
fn a_batch_records_only_the_writes_meant_as_authored() {
    let engine = engine();
    engine
        .set_controls(&[
            ControlWrite::new("vca", "level", 0.75.into()),
            ControlWrite::performed("osc", "frequency", "330".into()),
        ])
        .unwrap();

    let level = engine.get_control("vca", "level").unwrap();
    assert_eq!(level, ControlValue::Number(0.75));
    let frequency = engine.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(330.0));
    assert_eq!(authored(&engine, 1, "level"), 0.75);
    assert_eq!(authored(&engine, 0, "frequency"), 440.0);
}
