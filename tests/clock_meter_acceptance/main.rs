//! Acceptance tests for the clock's meter, written from the spec alone.
//!
//! Spec summary: the clock has a whole-number `beats_per_bar` control and
//! config key (0 to 32, default 0 = no meter) and three read-only integer
//! telemetry controls updated per block: `bar` (from 1), `beat_in_bar`
//! (from 1) and `meter` (beats per bar in force for the current bar). All three
//! read 0 with no meter. A meter set on a clock with none counts bars from
//! the last reset (beat 0) at once; changing an existing meter is adopted at
//! the next bar line, and bars already played keep their numbers; a reset
//! returns to bar 1, beat 1 and adopts a pending meter at once. A meter write
//! can be timed like any control write. `ClockSummary` carries `bar`,
//! `beat_in_bar` and `beats_per_bar` (omitted when None), built by
//! `ClockSummary::read`. `NextBar` (control and edit timing) takes an
//! optional `beats_per_bar`: None lands on the clock's own next bar line,
//! with no meter it falls back to 4, and a given value counts multiples from
//! beat 0.
//!
//! The rig drives a live invention through a capturing backend, one 64-frame
//! block at a time, at 225 bpm (a beat is exactly 200 blocks at 48 kHz), and
//! samples at the middle of a beat so no check sits on a bar line.
//!
//! Run with `cargo test --test clock_meter_acceptance`.

use fugue::rpc::{ClockSummary, ControlTiming, ControlWhen, EditWhen};
use fugue::{
    ControlValue, ControlWrite, ControlWriteIntent, Invention, ModuleRegistry, RenderEngine,
    RunningInvention,
};
use serde_json::{json, Value};

mod changing;
mod counting;
mod timing;

#[path = "../support/pump.rs"]
mod pump;

use pump::{Pump, BLOCK, RATE};

const BPM: f64 = 225.0;

fn document(clock_config: Value) -> Value {
    let mut config = json!({ "bpm": BPM });
    for (key, value) in clock_config.as_object().into_iter().flatten() {
        config[key] = value.clone();
    }
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": config },
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    })
}

struct Rig {
    running: RunningInvention,
    pump: Pump,
}

/// What the clock reports at a moment: bar, beat in the bar, meter.
type Reading = (u32, u32, u32);

impl Rig {
    fn start(clock_config: Value) -> Rig {
        let invention: Invention = serde_json::from_value(document(clock_config)).unwrap();
        let (running, pump) = pump::play(invention);
        let rig = Rig { running, pump };
        rig.block();
        rig
    }

    fn block(&self) {
        self.pump.render(1);
    }

    fn number(&self, key: &str) -> f64 {
        match self.running.get_control("clock", key) {
            Ok(ControlValue::Number(n)) => f64::from(n),
            other => panic!("clock {key}: {other:?}"),
        }
    }

    fn position(&self) -> f64 {
        self.number("position")
    }

    /// Renders blocks until the clock has reached `beat` since its reset.
    fn run_to(&self, beat: f64) {
        for _ in 0..200_000 {
            if self.position() >= beat {
                return;
            }
            self.block();
        }
        panic!("the clock never reached beat {beat}");
    }

    fn set(&self, key: &str, value: f32) {
        self.running
            .set_control("clock", key, ControlValue::Number(value))
            .unwrap_or_else(|e| panic!("set {key}: {e:?}"));
    }

    fn summary(&self) -> ClockSummary {
        ClockSummary::read("clock", |key| self.running.get_control("clock", key).ok())
    }

    fn reading(&self) -> Reading {
        (
            self.number("bar") as u32,
            self.number("beat_in_bar") as u32,
            self.number("meter") as u32,
        )
    }

    /// A write of the oscillator's frequency at `when`.
    fn timed_frequency(&self, hz: f32, when: ControlWhen) {
        let write = ControlWrite {
            intent: ControlWriteIntent::Perform,
            timing: ControlTiming {
                when: Some(when),
                ttl_ms: None,
            },
            ..ControlWrite::new("osc", "frequency", ControlValue::Number(hz))
        };
        let acks = self.running.write_controls(&[write]);
        assert!(acks.error.is_none(), "{:?}", acks.error);
    }

    fn frequency(&self) -> f32 {
        match self.running.get_control("osc", "frequency") {
            Ok(ControlValue::Number(n)) => n,
            other => panic!("{other:?}"),
        }
    }
}

fn next_bar(beats_per_bar: Option<f32>) -> ControlWhen {
    ControlWhen::NextBar {
        beats_per_bar,
        clock: None,
    }
}
