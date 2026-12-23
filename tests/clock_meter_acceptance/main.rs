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

/// "An invention that doesn't set it loads, plays and saves as before";
/// "With no meter set, the clock reports no bar, and its beat counts are
/// unchanged."
#[test]
fn a_clock_without_a_meter_reports_no_bar_and_keeps_its_beat_counts() {
    let rig = Rig::start(json!({}));
    rig.run_to(5.5);
    assert_eq!(rig.number("beats_per_bar"), 0.0);
    assert_eq!(rig.reading(), (0, 0, 0));
    assert!((rig.position() - 5.5).abs() < 0.05, "{}", rig.position());
    assert!(rig.number("elapsed") >= rig.position());

    let summary = rig.summary();
    assert_eq!((summary.bar, summary.beat_in_bar), (None, None));
    assert_eq!(summary.beats_per_bar, None);
    assert_eq!(summary.bpm, Some(BPM as f32));
    assert!(summary.beats.unwrap() >= 5.0);
    let wire = serde_json::to_value(&summary).unwrap();
    for key in ["bar", "beat_in_bar", "beats_per_bar"] {
        assert!(wire.get(key).is_none(), "{key} omitted: {wire}");
    }
}

/// "Its default, 0, means no meter ... loads, plays and saves as before."
#[test]
fn a_document_without_a_meter_saves_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut invention: Invention = serde_json::from_value(document(json!({}))).unwrap();
    let before = invention.to_json().unwrap();
    assert!(!before.contains("beats_per_bar"), "{before}");
    let path = dir.path().join("piece.json");
    invention.save_to_file(&path).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved["modules"][0]["config"].get("beats_per_bar").is_none());
    // Saving a document with no new feature declares no newer core than it
    // did before.
    assert_eq!(saved.get("minimum_core_version"), None, "{saved}");
    invention = Invention::from_file(path.to_str().unwrap()).unwrap();
    assert_eq!(invention.modules.len(), 3);
}

/// "The clock has a whole-number `beats_per_bar` ... config key."
#[test]
fn a_meter_in_the_config_is_kept_when_the_document_is_saved_and_read_again() {
    let invention: Invention =
        serde_json::from_value(document(json!({"beats_per_bar": 3}))).unwrap();
    let json = invention.to_json().unwrap();
    let again: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(again["modules"][0]["config"]["beats_per_bar"], json!(3));
    assert!(Invention::from_json(&json).is_ok());

    let built = ModuleRegistry::default().build("clock", RATE, &json!({ "beats_per_bar": 32 }));
    assert!(built.is_ok(), "32 beats a bar is within the range");
}

/// "With a meter set, the clock's telemetry reports the bar (from 1) and the
/// beat within the bar (from 1), counted from its last reset."
#[test]
fn a_meter_in_the_config_counts_bars_and_beats_from_one() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    let mut seen = Vec::new();
    for half in 0..10 {
        rig.run_to(f64::from(half) + 0.5);
        seen.push(rig.reading());
    }
    let expected: Vec<Reading> = vec![
        (1, 1, 4),
        (1, 2, 4),
        (1, 3, 4),
        (1, 4, 4),
        (2, 1, 4),
        (2, 2, 4),
        (2, 3, 4),
        (2, 4, 4),
        (3, 1, 4),
        (3, 2, 4),
    ];
    assert_eq!(seen, expected);
    assert_eq!(rig.number("beats_per_bar"), 4.0);
}

/// "The status summary carries each clock's bar, beat within the bar and
/// beats per bar beside the beat count it carries today."
#[test]
fn the_summary_reads_a_clocks_bar_beat_and_meter_beside_its_beats() {
    let rig = Rig::start(json!({ "beats_per_bar": 3 }));
    rig.run_to(4.5);
    let summary = rig.summary();
    assert_eq!(summary.id, "clock");
    assert_eq!(summary.bar, Some(2));
    assert_eq!(summary.beat_in_bar, Some(2));
    assert_eq!(summary.beats_per_bar, Some(3));
    assert_eq!(summary.bpm, Some(BPM as f32));
    assert!((summary.beats.unwrap() - 4.5).abs() < 0.1);
    let wire = serde_json::to_value(&summary).unwrap();
    assert_eq!(wire["bar"], json!(2));
    assert_eq!(wire["beat_in_bar"], json!(2));
    assert_eq!(wire["beats_per_bar"], json!(3));
}

/// The constructor reads controls by key, and a clock with no meter in force
/// reports none of the three.
#[test]
fn reading_a_summary_from_controls_leaves_bar_fields_out_without_a_meter() {
    let controls = |bar: f32, beat: f32, meter: f32| {
        move |key: &str| {
            let n = match key {
                "bpm" => 90.0,
                "elapsed" => 6.5,
                "bar" => bar,
                "beat_in_bar" => beat,
                "meter" => meter,
                _ => return None,
            };
            Some(ControlValue::Number(n))
        }
    };
    let metered = ClockSummary::read("lead", controls(2.0, 3.0, 4.0));
    assert_eq!(metered.id, "lead");
    assert_eq!(metered.bpm, Some(90.0));
    assert_eq!(metered.beats, Some(6.5));
    assert_eq!(
        (metered.bar, metered.beat_in_bar, metered.beats_per_bar),
        (Some(2), Some(3), Some(4))
    );
    let bare = ClockSummary::read("lead", controls(0.0, 0.0, 0.0));
    assert_eq!(
        (bare.bar, bare.beat_in_bar, bare.beats_per_bar),
        (None, None, None)
    );
    let missing = ClockSummary::read("lead", |_| None);
    assert_eq!(
        (missing.bpm, missing.beats, missing.bar),
        (None, None, None)
    );
    // A summary from an older daemon, without the new fields, still reads.
    let old: ClockSummary =
        serde_json::from_value(json!({ "id": "c", "bpm": 120.0, "beats": 2.0 })).unwrap();
    assert_eq!(
        (old.bar, old.beat_in_bar, old.beats_per_bar),
        (None, None, None)
    );
}

/// The three telemetry controls are read-only, like `position`.
#[test]
fn bar_beat_and_meter_cannot_be_written() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(1.5);
    for key in ["bar", "beat_in_bar", "meter"] {
        let write = rig
            .running
            .set_control("clock", key, ControlValue::Number(9.0));
        assert!(write.is_err(), "{key} is read-only telemetry");
    }
    rig.block();
    assert_eq!(rig.reading(), (1, 2, 4));
}

/// "The clock has a whole-number `beats_per_bar` control" of 0 to 32: a write
/// past either end is held there.
#[test]
fn a_meter_outside_0_to_32_is_held_at_the_nearest_end() {
    for (written, held) in [(33.0, 32), (32.0, 32), (-3.0, 0)] {
        let rig = Rig::start(json!({}));
        rig.run_to(0.5);
        rig.set("beats_per_bar", written);
        rig.run_to(2.5);
        assert_eq!(rig.number("beats_per_bar"), f64::from(held), "{written}");
        let reading = if held == 0 { (0, 0, 0) } else { (1, 3, held) };
        assert_eq!(rig.reading(), reading, "{written}");
    }
}

#[test]
fn a_meter_that_is_not_a_whole_number_is_refused() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(0.5);
    for written in [3.4, f32::NAN] {
        let write = ControlValue::Number(written);
        let refused = rig.running.set_control("clock", "beats_per_bar", write);
        assert!(refused.is_err(), "{written}");
    }
    rig.run_to(4.5);
    assert_eq!(rig.reading(), (2, 1, 4));
}

#[test]
fn a_document_with_a_meter_that_is_not_a_whole_number_of_0_to_32_is_refused() {
    let loads = |meter: &Value| {
        let doc = document(json!({ "beats_per_bar": meter }));
        let mut engine = RenderEngine::new(RATE);
        engine
            .load_json(&doc.to_string())
            .map_err(|e| e.to_string())
    };
    loads(&json!(32)).unwrap();
    for meter in [json!(-1), json!(33), json!(3.5), json!("4"), json!(true)] {
        let refusal = loads(&meter).expect_err("refused");
        assert!(refusal.contains("beats_per_bar"), "{meter}: {refusal}");
    }
}
