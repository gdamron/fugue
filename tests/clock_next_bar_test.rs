//! A "next bar" write waiting on a clock whose bar lines move before it
//! lands: it follows them.

use fugue::rpc::{ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite, ControlWriteIntent, Invention, RunningInvention};
use serde_json::json;

#[path = "support/pump.rs"]
mod pump;

fn number(running: &RunningInvention, module: &str, key: &str) -> f32 {
    match running.get_control(module, key) {
        Ok(ControlValue::Number(n)) => n,
        other => panic!("{module}.{key}: {other:?}"),
    }
}

#[test]
fn a_waiting_next_bar_write_follows_a_meter_set_on_a_clock_without_one() {
    // 225 bpm at 48 kHz: a beat is 200 blocks of 64 frames.
    let invention: Invention = serde_json::from_value(json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 225.0 } },
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    }))
    .unwrap();
    let (running, pump) = pump::play(invention);
    let run_to = |beat: f32| {
        // Ten beats' worth of blocks: far past every beat asked for.
        for _ in 0..2000 {
            if number(&running, "clock", "position") >= beat {
                return;
            }
            pump.render(1);
        }
        panic!("the clock never reached beat {beat}");
    };

    run_to(4.5);
    // No meter: the next bar is beat 8, 4 beats from beat 0.
    let write = ControlWrite {
        intent: ControlWriteIntent::Perform,
        timing: ControlTiming {
            when: Some(ControlWhen::NextBar {
                beats_per_bar: None,
                clock: None,
            }),
            ttl_ms: None,
        },
        ..ControlWrite::new("osc", "frequency", ControlValue::Number(330.0))
    };
    assert!(running.write_controls(&[write]).error.is_none());
    run_to(5.5);
    // Bars of 3 from beat 0 put the next line at 6, not 8.
    running
        .set_control("clock", "beats_per_bar", ControlValue::Number(3.0))
        .unwrap();
    run_to(5.9);
    assert_eq!(number(&running, "osc", "frequency"), 220.0);
    run_to(6.5);
    assert_eq!(number(&running, "osc", "frequency"), 330.0, "on beat 6");
}
