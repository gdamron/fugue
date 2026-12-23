//! The clock's gates, tempo and meter, as heard and read back.

use super::*;
use crate::control_request::{apply_declared, RtValue};
use crate::MAX_BLOCK;

fn bpm_output(clock: &Clock, frames: usize) -> Vec<f32> {
    let index = clock.output_port_index("bpm").expect("a bpm output");
    clock.output_block(index)[..frames].to_vec()
}

#[test]
fn the_bpm_output_carries_the_tempo_on_every_sample() {
    let mut clock = Clock::new(48_000, 97.5);
    clock.process(MAX_BLOCK);
    assert!(bpm_output(&clock, MAX_BLOCK).iter().all(|&bpm| bpm == 97.5));

    apply_declared(&mut clock, BPM, RtValue::F32(140.0)).unwrap();
    clock.process(64);
    assert!(bpm_output(&clock, 64).iter().all(|&bpm| bpm == 140.0));
    assert_eq!(clock.get_output("bpm").unwrap(), 140.0);
}

#[test]
fn the_bpm_output_carries_no_gates_and_leaves_the_gate_outputs_in_place() {
    let clock = Clock::new(48_000, 120.0);
    assert_eq!(
        clock.outputs(),
        &["beat", "beat_d4", "beat_d2", "beat_x2", "beat_x4", "beat_x8", "bpm"]
    );
    assert!(clock.gate_beats("bpm").is_none());
    assert_eq!(
        clock.gate_beats("beat_x4").map(|(_, beats)| beats),
        Some(0.25)
    );
    assert_eq!(
        clock.gate_beats("beat_x8").map(|(_, beats)| beats),
        Some(0.125)
    );
}

#[test]
fn beat_x8_at_90_bpm_rises_where_beat_x4_at_180_bpm_does() {
    // A clock at 90 bpm on `beat_x8` steps a 32nd-note grid exactly as one
    // at 180 bpm on `beat_x4` does: the same rising samples.
    let rises = |bpm: f64, port: &str| {
        let mut clock = Clock::new(44_100, bpm);
        let index = clock.output_port_index(port).unwrap();
        let mut rises = Vec::new();
        let mut last = 0.0;
        for block in 0..(441_000 / MAX_BLOCK) {
            clock.process(MAX_BLOCK);
            for (i, &gate) in clock.output_block(index)[..MAX_BLOCK].iter().enumerate() {
                if gate > 0.5 && last <= 0.5 {
                    rises.push(block * MAX_BLOCK + i);
                }
                last = gate;
            }
        }
        rises
    };
    let thirty_seconds = rises(90.0, "beat_x8");
    assert_eq!(thirty_seconds.len(), 120);
    assert_eq!(thirty_seconds, rises(180.0, "beat_x4"));
}

#[test]
fn adding_the_bpm_output_leaves_the_gates_unchanged() {
    // The gates a 120 bpm clock rises on at 48 kHz: every 24,000 samples
    // for `beat`, from sample 0 (the first output sample is one past it).
    let mut clock = Clock::new(48_000, 120.0);
    let beat = clock.output_port_index("beat").unwrap();
    let mut rises = Vec::new();
    let mut last = 0.0;
    for block in 0..(100_000 / MAX_BLOCK) {
        clock.process(MAX_BLOCK);
        for (i, &gate) in clock.output_block(beat)[..MAX_BLOCK].iter().enumerate() {
            if gate > 0.5 && last <= 0.5 {
                rises.push(block * MAX_BLOCK + i);
            }
            last = gate;
        }
    }
    assert_eq!(&rises[..4], &[0, 23_999, 47_999, 71_999]);
}

/// Samples in the first beat at 120 bpm (24,000 of them) with `beat` high.
fn first_gate(clock: &mut Clock) -> usize {
    let beat = clock.output_port_index("beat").unwrap();
    (0..24_000)
        .filter(|_| {
            clock.process(1);
            clock.output_block(beat)[0] > 0.5
        })
        .count()
}

#[test]
fn gate_length_is_the_share_of_the_beat_the_gate_is_high_kept_to_0_to_1() {
    for (written, share) in [(0.25, 0.25), (0.5, 0.5), (0.0, 0.0), (3.0, 1.0)] {
        let mut clock = Clock::new(48_000, 120.0);
        apply_declared(&mut clock, GATE_LENGTH, RtValue::F32(written)).unwrap();
        let high = first_gate(&mut clock) as f32;
        assert!((high - share * 24_000.0).abs() <= 1.0, "{written}: {high}");
    }
}

#[test]
fn a_config_sets_the_tempo_gate_length_and_meter() {
    let config = serde_json::json!({ "bpm": 90.0, "gate_length": 0.5, "beats_per_bar": 3 });
    let surface = ClockFactory.build(48_000, &config).unwrap();
    let surface = surface.control_surface.unwrap();
    for (key, expected) in [("bpm", 90.0), ("gate_length", 0.5), ("beats_per_bar", 3.0)] {
        let shown = surface.get_control(key).unwrap().as_number().unwrap();
        assert_eq!(shown, expected, "{key}");
    }
    let wrong = serde_json::json!({ "beats_per_bar": 2.5 });
    assert!(ClockFactory.build(48_000, &wrong).is_err());
}

#[test]
fn bars_and_beats_read_back_from_one() {
    let mut clock = Clock::new(48_000, 120.0);
    apply_declared(&mut clock, BEATS_PER_BAR, RtValue::I32(3)).unwrap();
    for beat in 0..7 {
        clock.process(1);
        let read = |key: &str| clock.get_control(key).unwrap() as i32;
        let expected = (3, 1 + beat / 3, 1 + beat % 3);
        assert_eq!((read("meter"), read("bar"), read("beat_in_bar")), expected);
        for _ in 0..23_999 {
            clock.process(1);
        }
    }
}
