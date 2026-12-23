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
fn each_gate_output_rises_as_far_apart_as_it_says() {
    // 24,000 samples a beat; a new clock's first sample is one past beat 0.
    let mut clock = Clock::new(48_000, 120.0);
    let ports = clock.outputs().len() - 1;
    let mut rises = vec![Vec::new(); ports];
    let mut last = vec![0.0; ports];
    for sample in 1..=8 * 24_000 {
        clock.process(1);
        for port in 0..ports {
            let gate = clock.output_block(port)[0];
            if gate > 0.5 && last[port] <= 0.5 {
                rises[port].push(sample);
            }
            last[port] = gate;
        }
    }
    for (port, rises) in rises.iter().enumerate() {
        let name = clock.outputs()[port];
        let (_, beats) = clock.gate_beats(name).unwrap();
        let apart = (beats * 24_000.0) as usize;
        let expected = (0..=8 * 24_000 / apart).map(|gate| (gate * apart).max(1));
        assert_eq!(*rises, expected.collect::<Vec<_>>(), "{name}");
    }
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
