//! One-shot playback, and the `mode` that turns it on.

use super::tests::{pulse, surface_of};
use super::*;
use crate::music::Note;

/// A one-shot pattern reset after its clock kept running plays its first
/// step at the clock's length, not the whole time it waited.
#[test]
fn a_finished_one_shot_reset_late_keeps_the_clocks_step_length() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(2)
        .with_gate_length(0.5)
        .with_one_shot(true)
        .with_pattern(vec![Step::note(0), Step::note(4)]);
    let mut high = 0;
    // Two steps, the edge that ends the pattern, three ignored edges, then a
    // reset with the seventh edge.
    for edge in 0..7 {
        high = 0;
        for sample in 0..100 {
            let on = if sample == 0 { 1.0 } else { 0.0 };
            seq.set_input("clock", on).unwrap();
            seq.set_input("reset", if edge == 6 { on } else { 0.0 })
                .unwrap();
            seq.process(1);
            high += (seq.get_output("gate").unwrap() > 0.5) as u32;
        }
    }
    assert!(
        (45..=55).contains(&high),
        "half of a 100-sample step: {high}"
    );
}

#[test]
fn test_one_shot_plays_once_and_fires_end() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(4)
        .with_pattern(vec![
            Step::note(0),
            Step::note(2),
            Step::note(4),
            Step::note(5),
        ])
        .with_one_shot(true);

    // Steps 0..3 play normally; end stays low throughout.
    for expected_step in 0..4 {
        pulse(&mut seq);
        assert_eq!(seq.current_step(), expected_step);
        assert_eq!(
            seq.get_output("ended").unwrap(),
            0.0,
            "end must stay low mid-pattern"
        );
        assert!(seq.get_output("frequency").unwrap() > 0.0);
    }

    // The next clock edge marks the final step's completion: silence + end.
    pulse(&mut seq);
    assert_eq!(
        seq.get_output("ended").unwrap(),
        1.0,
        "end fires at completion"
    );
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0, "voice is silent");
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);

    // Further clocks are ignored; end stays latched (exactly one rising edge).
    for _ in 0..3 {
        pulse(&mut seq);
        assert_eq!(seq.get_output("ended").unwrap(), 1.0);
        assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    }
}

#[test]
fn test_one_shot_reset_rearms() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(2)
        .with_pattern(vec![Step::note(0), Step::note(2)])
        .with_one_shot(true);

    for _ in 0..3 {
        pulse(&mut seq);
    }
    assert_eq!(seq.get_output("ended").unwrap(), 1.0);

    // Reset clears the latch and re-arms playback from step 0.
    seq.set_input("reset", 1.0).unwrap();
    seq.process(1);
    seq.set_input("reset", 0.0).unwrap();
    seq.process(1);
    assert_eq!(seq.get_output("ended").unwrap(), 0.0, "reset clears end");

    pulse(&mut seq);
    let first = Note::new(DEFAULT_ROOT_NOTE).frequency();
    assert!(
        (seq.get_output("frequency").unwrap() - first).abs() < 0.01,
        "plays again from step 0 after reset"
    );
    pulse(&mut seq);
    pulse(&mut seq);
    assert_eq!(
        seq.get_output("ended").unwrap(),
        1.0,
        "second playthrough ends too"
    );
}

#[test]
fn test_switching_to_loop_clears_finished() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(2)
        .with_pattern(vec![Step::note(0), Step::note(2)])
        .with_one_shot(true);

    for _ in 0..3 {
        pulse(&mut seq);
    }
    assert_eq!(seq.get_output("ended").unwrap(), 1.0);

    seq.set_control("mode", 0.0).unwrap(); // back to loop
    pulse(&mut seq);
    assert_eq!(
        seq.get_output("ended").unwrap(),
        0.0,
        "loop mode clears end"
    );
    assert!(
        seq.get_output("frequency").unwrap() > 0.0,
        "playback resumes"
    );
}

#[test]
fn test_loop_mode_end_never_fires() {
    let mut seq = StepSequencer::new(44100)
        .with_step_count(2)
        .with_pattern(vec![Step::note(0), Step::note(2)]);

    for _ in 0..10 {
        pulse(&mut seq);
        assert_eq!(seq.get_output("ended").unwrap(), 0.0);
    }
    // Wrapped several times, still playing.
    assert!(seq.get_output("frequency").unwrap() > 0.0);
}

#[test]
fn test_mode_control_round_trips() {
    let seq = StepSequencer::new(44100);
    let meta = Module::controls(&seq);
    assert_eq!(meta.iter().filter(|c| c.key == "mode").count(), 1);

    let surface = surface_of(serde_json::json!({}));
    assert_eq!(surface.get_control("mode").unwrap(), "loop".into());
    surface.set_control("mode", "one_shot".into()).unwrap();
    assert_eq!(surface.get_control("mode").unwrap(), "one_shot".into());
    assert!(surface.set_control("mode", "bounce".into()).is_err());
    let built = surface_of(serde_json::json!({ "mode": "one_shot" }));
    assert_eq!(built.get_control("mode").unwrap(), "one_shot".into());
}
