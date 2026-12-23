//! The step sequencer's own playback and controls. The voice it shares with
//! the cell sequencer is covered in that module's `tests` and `grace_tests`.

use super::*;
use crate::music::Note;

#[test]
fn test_step_sequencer_basic() {
    let mut seq = StepSequencer::new(44100)
        .with_root_note(48)
        .with_step_count(4)
        .with_pattern(vec![
            Step::note(0),
            Step::rest(),
            Step::note(7),
            Step::note(5),
        ]);

    // Initially at step 0
    assert_eq!(seq.current_step(), 0);

    // First gate - should stay at step 0 and output frequency
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);

    let freq = seq.get_output("frequency").unwrap();
    assert!(freq > 0.0, "Should have frequency at step 0 (note)");
    assert_eq!(seq.current_step(), 0);

    // Gate low
    seq.set_input("clock", 0.0).unwrap();
    seq.process(1);

    // Second gate - advance to step 1 (rest)
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);

    assert_eq!(seq.current_step(), 1);
    let freq = seq.get_output("frequency").unwrap();
    assert_eq!(freq, 0.0, "Should have no frequency at rest step");
}

#[test]
fn test_step_sequencer_wrapping() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(4)
        .with_pattern(vec![Step::note(0); 4]);

    // Advance through all steps
    for expected_step in 0..8 {
        seq.set_input("clock", 1.0).unwrap();
        seq.process(1);
        assert_eq!(seq.current_step(), expected_step % 4);

        seq.set_input("clock", 0.0).unwrap();
        seq.process(1);
    }
}

#[test]
fn test_step_sequencer_reset() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(8)
        .with_pattern(vec![Step::note(0); 8]);

    // Advance a few steps
    for _ in 0..5 {
        seq.set_input("clock", 1.0).unwrap();
        seq.process(1);
        seq.set_input("clock", 0.0).unwrap();
        seq.process(1);
    }

    assert!(seq.current_step() > 0);

    // Reset
    seq.set_input("reset", 1.0).unwrap();
    seq.process(1);

    assert_eq!(seq.current_step(), 0);
}

/// A reset on a clock edge under a sounding note drops the gate for one
/// sample, so the restarted step's note retriggers its envelope.
#[test]
fn a_reset_on_an_edge_under_a_held_note_retriggers_it() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(3)
        .with_gate_length(0.9)
        .with_pattern(vec![Step::note(0), Step::note(4), Step::held()]);
    // Two steps 100 samples apart; the second's gate is still high.
    for _ in 0..2 {
        seq.set_input("clock", 1.0).unwrap();
        seq.process(1);
        seq.set_input("clock", 0.0).unwrap();
        for _ in 0..99 {
            seq.process(1);
        }
    }
    assert_eq!(seq.get_output("gate").unwrap(), 1.0);
    seq.set_input("reset", 1.0).unwrap();
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0, "the forced release");
    seq.set_input("reset", 0.0).unwrap();
    seq.set_input("clock", 0.0).unwrap();
    seq.process(1);
    assert_eq!(seq.get_output("gate").unwrap(), 1.0, "the new attack");
    assert_eq!(seq.current_step(), 0);
}

/// A clock that resets on every edge still sets how long a step is, so a
/// gate lasts its share of the real step.
#[test]
fn resets_on_every_edge_keep_the_step_length_measured() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(2)
        .with_gate_length(0.5)
        .with_pattern(vec![Step::note(0), Step::note(4)]);
    let mut high = 0;
    for edge in 0..4 {
        high = 0;
        for sample in 0..100 {
            let on = if sample == 0 { 1.0 } else { 0.0 };
            seq.set_input("clock", on).unwrap();
            seq.set_input("reset", on).unwrap();
            seq.process(1);
            high += (seq.get_output("gate").unwrap() > 0.5) as u32;
        }
        assert_eq!(seq.current_step(), 0, "edge {edge}");
    }
    assert!(
        (45..=55).contains(&high),
        "half of a 100-sample step: {high}"
    );
}

/// The clock edge after a reset plays step 0, not step 1, also when both
/// rise together.
#[test]
fn the_edge_after_a_reset_plays_the_first_step() {
    let notes = vec![Step::note(0), Step::note(4), Step::note(7)];
    let step_0 = Note::new(DEFAULT_ROOT_NOTE).frequency();
    for together in [false, true] {
        let mut seq = StepSequencer::new(44100)
            .with_step_count(3)
            .with_pattern(notes.clone());
        pulse(&mut seq);
        pulse(&mut seq);
        seq.set_input("reset", 1.0).unwrap();
        if !together {
            seq.process(1);
        }
        seq.set_input("clock", 1.0).unwrap();
        seq.process(1);
        seq.set_input("clock", 0.0).unwrap();
        seq.set_input("reset", 0.0).unwrap();
        seq.process(1);
        assert_eq!(seq.current_step(), 0, "together: {together}");
        let frequency = seq.get_output("frequency").unwrap();
        assert!((frequency - step_0).abs() < 0.01, "together: {together}");
    }
}

#[test]
fn test_step_sequencer_repeated_notes_retrigger() {
    let mut seq = StepSequencer::new(10)
        .with_step_count(2)
        .with_gate_length(0.6)
        .with_pattern(vec![Step::note(0), Step::note(0)]);

    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);
    assert_eq!(seq.get_output("gate").unwrap(), 1.0);

    seq.set_input("clock", 0.0).unwrap();
    for _ in 0..4 {
        seq.process(1);
    }
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);

    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);
    assert_eq!(seq.current_step(), 1);
    assert_eq!(seq.get_output("gate").unwrap(), 1.0);
}

#[test]
fn steps_sound_their_offset_from_the_root_note() {
    let mut seq = StepSequencer::new(44100)
        .with_root_note(60)
        .with_pattern(vec![Step::note(0), Step::note(12)]);
    for (name, hz) in [("C4", 261.63), ("C5", 523.25)] {
        pulse(&mut seq);
        let sounded = seq.get_output("frequency").unwrap();
        assert!((sounded - hz).abs() < 0.01, "{name}: {sounded}");
    }
}

/// A clock's word on its next step replaces the gap the next edge closes.
#[test]
fn an_expected_step_length_replaces_the_measured_one() {
    let gate = |expected: Option<u32>| {
        let mut seq = StepSequencer::new(1000)
            .with_gate_length(0.5)
            .with_pattern(vec![Step::note(0); 4]);
        for sample in 0..100 {
            seq.set_input("clock", if sample == 0 { 1.0 } else { 0.0 })
                .unwrap();
            seq.process(1);
        }
        if let Some(samples) = expected {
            seq.expect_clock_step(samples);
        }
        let mut high = 0;
        for sample in 0..300 {
            seq.set_input("clock", if sample == 0 { 1.0 } else { 0.0 })
                .unwrap();
            seq.process(1);
            high += usize::from(seq.get_output("gate").unwrap() > 0.5);
        }
        high
    };
    // Each less the first note's still high gate dipping for a sample.
    assert_eq!((gate(None), gate(Some(200))), (48, 98));
}

#[test]
fn test_step_sequencer_empty_pattern() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(4)
        .with_pattern(vec![]); // Empty pattern

    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);

    // Should treat as rests
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);
}

#[test]
fn test_step_sequencer_step_output() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(4)
        .with_pattern(vec![Step::note(0); 4]);

    for expected in 0..4 {
        seq.set_input("clock", 1.0).unwrap();
        seq.process(1);
        assert_eq!(seq.get_output("step").unwrap(), expected as f32);

        seq.set_input("clock", 0.0).unwrap();
        seq.process(1);
    }
}

#[test]
fn test_step_sequencer_negative_note_offset() {
    let mut seq = StepSequencer::new(44100)
        .with_root_note(60) // C4
        .with_pattern(vec![Step::note(-12)]); // Should be C3

    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);

    let freq = seq.get_output("frequency").unwrap();
    let expected = Note::new(48).frequency(); // C3
    assert!((freq - expected).abs() < 0.01);
}

#[test]
fn test_step_sequencer_controls_affect_processing() {
    let mut seq = StepSequencer::new(44100).with_pattern(vec![Step::note(0)]);

    // Set root_note via control and verify it affects output
    seq.set_control("root_note", 60.0).unwrap();
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);

    let freq = seq.get_output("frequency").unwrap();
    let expected = Note::new(60).frequency();
    assert!((freq - expected).abs() < 0.01);

    // Change root_note and verify output changes
    seq.set_control("root_note", 72.0).unwrap();
    seq.process(1);

    let freq = seq.get_output("frequency").unwrap();
    let expected = Note::new(72).frequency();
    assert!((freq - expected).abs() < 0.01);
}

/// The surface a step sequencer built from `config` has.
pub(super) fn surface_of(config: serde_json::Value) -> Arc<dyn crate::ControlSurface> {
    let built = StepSequencerFactory.build(44100, &config).unwrap();
    assert!(built.handles.is_empty());
    built.control_surface.unwrap()
}

fn number(surface: &Arc<dyn crate::ControlSurface>, key: &str) -> f32 {
    surface.get_control(key).unwrap().as_number().unwrap()
}

#[test]
fn test_step_sequencer_factory_builds_its_surface() {
    let surface = surface_of(serde_json::json!({
        "root_note": 36,
        "step_count": 8,
        "gate_length": 0.75,
    }));
    assert_eq!(number(&surface, "root_note"), 36.0);
    assert_eq!(number(&surface, "step_count"), 8.0);
    assert_eq!(number(&surface, "gate_length"), 0.75);
}

/// Drives one full clock pulse (rising edge + release) through the sequencer.
pub(super) fn pulse(seq: &mut StepSequencer) {
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);
    seq.set_input("clock", 0.0).unwrap();
    seq.process(1);
}

#[test]
fn grace_duration_is_configured_in_seconds_and_clamped() {
    let build = |config: serde_json::Value| number(&surface_of(config), "grace_duration");
    assert_eq!(build(serde_json::json!({})), 0.06);
    assert_eq!(build(serde_json::json!({ "grace_duration": 0.08 })), 0.08);
    assert_eq!(build(serde_json::json!({ "grace_duration": 80.0 })), 0.2);
    assert_eq!(
        build(serde_json::json!({ "grace_duration": 0.0001 })),
        0.005
    );
}
