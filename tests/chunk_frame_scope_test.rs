//! A module in a loop run in chunks knows the sample each chunk starts on.
use fugue::{ControlValue, RenderEngine};
use serde_json::json;

/// A clock edge reaches a scheduler inside a loop through a delay at sample
/// 2879, and its entry takes `o`'s level back from a write made by hand
/// before then, whichever chunk of the block the edge falls in.
#[test]
fn an_entry_on_a_later_chunk_takes_a_held_control_back() {
    const ENTRY: usize = 2879;
    let cable = |a: &str, ap: &str, b: &str, bp: &str| json!({ "from": a, "from_port": ap, "to": b, "to_port": bp });
    let level_after = |min: usize, before: usize| {
        let min_time = min as f64 / 48_000.0;
        let doc = json!({ "version": "1.0.0", "modules": [
            { "id": "clk", "type": "clock", "config": { "bpm": 300.0, "gate_length": 0.02 } },
            { "id": "d", "type": "delay", "config": { "time": 0.01, "min_time": min_time, "feedback": 0.0 } },
            { "id": "sched", "type": "control_scheduler", "config": { "schedule": [
                { "at_step": 1, "module": "o", "control": "level", "value": 0.25 } ] } },
            { "id": "v", "type": "vca", "config": { "level": 0.1 } },
            { "id": "o", "type": "vca", "config": { "level": 0.9 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } } ],
          "connections": [ cable("clk", "beat_x4", "d", "audio"), cable("d", "audio", "sched", "clock"),
            cable("sched", "step", "v", "audio"), cable("v", "audio", "d", "audio"), cable("o", "audio", "dac", "audio") ] });
        let mut engine = RenderEngine::new(48_000);
        engine.load_json(&doc.to_string()).unwrap();
        engine.set_block_size(1);
        engine
            .render_interleaved(&mut vec![0.0; 2 * (ENTRY - before)])
            .unwrap();
        engine
            .perform_control("o", "level", ControlValue::Number(0.6))
            .unwrap();
        engine.set_block_size(1024);
        engine.render_interleaved(&mut vec![0.0; 2 * 1024]).unwrap();
        engine.get_control("o", "level").unwrap()
    };
    // Chunks of one frame, and of longer; the write some chunks before the entry.
    for chunk in [1, 24, 48, 96] {
        for chunks in [1, 2, 3, 5] {
            let level = level_after(chunk, chunk * chunks);
            assert_eq!(
                level,
                ControlValue::Number(0.25),
                "{chunks} chunks of {chunk}"
            );
        }
        assert_eq!(
            level_after(chunk, 0),
            ControlValue::Number(0.6),
            "at the entry"
        );
    }
}
