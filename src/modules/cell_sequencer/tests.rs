use super::*;
use crate::music::Note;

pub(super) fn pulse(module: &mut CellSequencer, port: &str) {
    module.set_input(port, 1.0).unwrap();
    module.process(1);
    module.set_input(port, 0.0).unwrap();
    module.process(1);
}

pub(super) fn advance_gate(module: &mut CellSequencer) {
    pulse(module, "clock");
}

#[test]
fn follow_cell_length_wraps_the_cycle_at_the_selected_cell_length() {
    // One 2-step cell, with a deliberately-wrong manual `step_count` of 4.
    let cell = || vec![vec![Step::note(0), Step::note(2)]];

    // follow_cell_length OFF (default): manual step_count=4 governs, so after three advances
    // the cursor is still climbing (step 2), not wrapped.
    let mut manual = CellSequencer::new(44_100)
        .with_step_count(4)
        .with_cells(cell());
    for _ in 0..3 {
        advance_gate(&mut manual);
    }
    assert_eq!(
        manual.current_step(),
        2,
        "manual step_count=4 keeps advancing past the 2-step cell"
    );

    // follow_cell_length ON: the selected cell's own length (2) governs, so the third
    // advance wraps back to step 0 with no `step_count` write.
    let mut auto = CellSequencer::new(44_100)
        .with_step_count(4)
        .with_follow_cell_length(true)
        .with_cells(cell());
    advance_gate(&mut auto);
    assert_eq!(auto.current_step(), 0);
    advance_gate(&mut auto);
    assert_eq!(auto.current_step(), 1);
    advance_gate(&mut auto);
    assert_eq!(
        auto.current_step(),
        0,
        "cell length 2 wraps the cycle regardless of step_count=4"
    );
}

#[test]
fn test_cell_sequencer_basic_playback() {
    let mut seq = CellSequencer::new(44_100).with_cells(vec![
        vec![Step::note(0), Step::rest(), Step::note(7)],
        vec![Step::note(12)],
    ]);

    advance_gate(&mut seq);
    assert!(seq.get_output("frequency").unwrap() > 0.0);
    assert_eq!(seq.get_output("cell").unwrap(), 0.0);

    advance_gate(&mut seq);
    assert_eq!(seq.get_output("step").unwrap(), 1.0);
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
}

#[test]
fn test_cell_sequencer_held_steps_continue_active_note() {
    let mut seq = CellSequencer::new(10)
        .with_step_count(3)
        .with_gate_length(0.4)
        .with_cells(vec![vec![Step::note(0), Step::held(), Step::rest()]]);

    advance_gate(&mut seq);
    let expected = Note::new(DEFAULT_ROOT_NOTE).frequency();
    assert!((seq.get_output("frequency").unwrap() - expected).abs() < 0.01);
    assert_eq!(seq.get_output("gate").unwrap(), 1.0);

    for _ in 0..2 {
        seq.process(1);
    }
    assert_eq!(
        seq.get_output("gate").unwrap(),
        1.0,
        "note followed by a held step should use a full-step gate"
    );

    advance_gate(&mut seq);
    assert_eq!(seq.current_step(), 1);
    assert!((seq.get_output("frequency").unwrap() - expected).abs() < 0.01);
    assert_eq!(seq.get_output("gate").unwrap(), 1.0);

    advance_gate(&mut seq);
    assert_eq!(seq.current_step(), 2);
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);
}

#[test]
fn test_cell_sequencer_held_chain_keeps_gate_high_across_step_boundaries() {
    // Regression: a held chain used to produce a one-sample gate dip at
    // every step boundary, which downstream ADSRs saw as a rising edge
    // and retriggered. With the fix the gate must stay continuously high
    // through the middle of any held chain.
    let mut seq = CellSequencer::new(48_000)
        .with_step_count(5)
        .with_cells(vec![vec![
            Step::note(0),
            Step::held(),
            Step::held(),
            Step::held(),
            Step::held(),
        ]]);

    const HIGH: usize = 3;
    const LOW: usize = 5;

    // Drive two complete clock periods so step_duration_samples gets
    // calibrated from samples_since_gate.
    for _ in 0..2 {
        seq.set_input("clock", 1.0).unwrap();
        for _ in 0..HIGH {
            seq.process(1);
        }
        seq.set_input("clock", 0.0).unwrap();
        for _ in 0..LOW {
            seq.process(1);
        }
    }

    // Now walk through two more periods (each one lands the sequencer in
    // a *middle* held step — the cell still has more held steps after).
    // The output gate must remain 1.0 every sample.
    for cycle in 0..2 {
        seq.set_input("clock", 1.0).unwrap();
        for sample in 0..HIGH {
            seq.process(1);
            assert_eq!(
                seq.get_output("gate").unwrap(),
                1.0,
                "held chain dropped gate during gate-high phase \
                 (cycle {}, sample {})",
                cycle,
                sample
            );
        }
        seq.set_input("clock", 0.0).unwrap();
        for sample in 0..LOW {
            seq.process(1);
            assert_eq!(
                seq.get_output("gate").unwrap(),
                1.0,
                "held chain dropped gate during gate-low phase \
                 (cycle {}, sample {})",
                cycle,
                HIGH + sample
            );
        }
    }
}

#[test]
fn test_held_step_before_new_note_releases_so_it_retriggers() {
    // Regression: a held step followed by a *new note* must release
    // its gate before the next clock edge so the note retriggers. It used to
    // fill the full step duration and rely on a one-sample boundary dip, which
    // vanishes at fractional step periods (fast tempos) — dropping the
    // retrigger and flattening the articulation. A held step followed by a
    // rest or the end of the chain still sustains fully
    // (see the held-chain and held-then-rest tests).
    let mut seq = CellSequencer::new(48_000)
        .with_step_count(4)
        .with_gate_length(0.5)
        .with_cells(vec![vec![
            Step::note(0),
            Step::held(),
            Step::note(7),
            Step::rest(),
        ]]);

    const HIGH: usize = 4;
    const LOW: usize = 6;
    let edge = |seq: &mut CellSequencer| {
        seq.set_input("clock", 1.0).unwrap();
        seq.process(HIGH);
        seq.set_input("clock", 0.0).unwrap();
        seq.process(LOW);
    };

    edge(&mut seq); // step 0: note(0); next is held -> gate bridges (continuous)
    edge(&mut seq); // step 1: held; next is note(7) -> must release before the edge
    assert_eq!(
        seq.get_output("gate").unwrap(),
        0.0,
        "held step before a new note must release so the note can retrigger"
    );

    // step 2: note(7) must retrigger — the gate rises again on its edge.
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);
    assert_eq!(seq.current_step(), 2);
    assert!(
        seq.get_output("gate").unwrap() > 0.5,
        "the new note's gate must rise (retrigger) after the held step released"
    );
}

#[test]
fn test_cell_sequencer_contextless_held_step_is_rest() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(1)
        .with_cells(vec![vec![Step::held()]]);

    advance_gate(&mut seq);

    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);
}

#[test]
fn test_cell_sequencer_sequence_change_clears_held_state() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![
            vec![Step::note(0), Step::held()],
            vec![Step::held(), Step::rest()],
        ]);

    advance_gate(&mut seq);
    pulse(&mut seq, "next_cell");

    assert_eq!(seq.current_cell(), 1);
    assert_eq!(seq.current_step(), 0);
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);
}

#[test]
fn test_cell_sequencer_next_cell_switches_immediately() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(3)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2), Step::note(4)],
            vec![Step::note(12), Step::note(14), Step::note(16)],
        ]);

    advance_gate(&mut seq);
    pulse(&mut seq, "next_cell");

    assert_eq!(seq.current_cell(), 1);
    assert_eq!(seq.current_step(), 0);
    assert_eq!(seq.get_output("cell").unwrap(), 1.0);
    let expected = Note::new(60).frequency();
    assert!((seq.get_output("frequency").unwrap() - expected).abs() < 0.01);

    advance_gate(&mut seq);
    let expected = Note::new(62).frequency();
    assert!((seq.get_output("frequency").unwrap() - expected).abs() < 0.01);
}

#[test]
fn test_cell_sequencer_waits_for_cycle_end_before_switching() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(3)
        .with_wait_for_cycle_end(true)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2), Step::note(4)],
            vec![Step::note(12), Step::note(14), Step::note(16)],
        ]);

    advance_gate(&mut seq);
    advance_gate(&mut seq);
    pulse(&mut seq, "next_cell");

    assert_eq!(seq.current_cell(), 0);
    assert_eq!(seq.current_step(), 1);

    advance_gate(&mut seq);
    assert_eq!(seq.current_cell(), 0);
    assert_eq!(seq.current_step(), 2);

    advance_gate(&mut seq);
    assert_eq!(seq.current_cell(), 1);
    assert_eq!(seq.current_step(), 0);
    let expected = Note::new(60).frequency();
    assert!((seq.get_output("frequency").unwrap() - expected).abs() < 0.01);
}

#[test]
fn test_cell_sequencer_wait_for_cycle_end_input_overrides_control() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(12)],
        ]);

    advance_gate(&mut seq);
    seq.set_input("wait_for_cycle_end", 1.0).unwrap();
    seq.set_input("next_cell", 1.0).unwrap();
    seq.process(1);

    assert_eq!(seq.current_cell(), 0);
    seq.set_input("clock", 1.0).unwrap();
    seq.process(1);
    seq.set_input("clock", 0.0).unwrap();
    seq.process(1);

    assert_eq!(seq.current_cell(), 0);

    advance_gate(&mut seq);
    assert_eq!(seq.current_cell(), 1);
}

#[test]
fn test_cell_sequencer_select_cell_control_queues_latest_request() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_wait_for_cycle_end(true)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(4), Step::note(5)],
            vec![Step::note(7), Step::note(9)],
        ]);

    advance_gate(&mut seq);
    seq.set_control("select_cell", 1.0).unwrap();
    seq.process(1);
    seq.set_control("select_cell", 2.0).unwrap();
    seq.process(1);

    advance_gate(&mut seq);
    advance_gate(&mut seq);
    assert_eq!(seq.current_cell(), 2);
}

#[test]
fn test_next_cell_control_advances_cell_and_resets_loop_count() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(7), Step::note(9)],
        ]);

    advance_gate(&mut seq);
    advance_gate(&mut seq);
    advance_gate(&mut seq); // wraps cell 0 once
    assert_eq!(seq.get_control("loop_count").unwrap(), 1.0);
    assert_eq!(seq.get_control("cell").unwrap(), 0.0);

    seq.set_control("next_cell", 1.0).unwrap();
    seq.process(1);

    assert_eq!(seq.current_cell(), 1);
    assert_eq!(seq.get_control("cell").unwrap(), 1.0);
    assert_eq!(seq.get_control("loop_count").unwrap(), 0.0);
    assert_eq!(seq.get_control("cell_count").unwrap(), 2.0);
}

#[test]
fn test_loop_count_increments_on_cell_wrap() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![vec![Step::note(0), Step::note(2)]]);

    advance_gate(&mut seq);
    advance_gate(&mut seq);
    assert_eq!(seq.get_control("loop_count").unwrap(), 0.0);
    advance_gate(&mut seq); // wraps to step 0 → loop completed
    assert_eq!(seq.get_control("loop_count").unwrap(), 1.0);
    advance_gate(&mut seq);
    advance_gate(&mut seq); // wraps again
    assert_eq!(seq.get_control("loop_count").unwrap(), 2.0);
}

#[test]
fn test_loop_mode_cell_end_never_fires() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![vec![Step::note(0), Step::note(2)]]);

    for _ in 0..8 {
        advance_gate(&mut seq);
        assert_eq!(seq.get_output("ended").unwrap(), 0.0);
    }
    assert!(
        seq.get_control("loop_count").unwrap() > 0.0,
        "the cell keeps looping"
    );
}

#[test]
fn test_cells_hold_long_sequences() {
    // A full through-composed lane (e.g. a 604-step Flow-of-Water voice)
    // fits in one cell; MAX_STEPS bounds bank-swap cost, not playback.
    let long: Vec<Step> = (0..604).map(|i| Step::note((i % 12) as i8)).collect();
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(604)
        .with_cells(vec![long])
        .with_one_shot(true);

    for _ in 0..604 {
        advance_gate(&mut seq);
        assert_eq!(seq.get_output("ended").unwrap(), 0.0);
    }
    advance_gate(&mut seq);
    assert_eq!(
        seq.get_output("ended").unwrap(),
        1.0,
        "ends after 604 steps"
    );
}

#[test]
fn test_cell_sequencer_velocity_follows_step_velocity() {
    let mut soft = Step::note(0);
    soft.velocity = Some(0.25);
    let mut seq = CellSequencer::new(10)
        .with_step_count(4)
        .with_cells(vec![vec![
            soft,
            Step::held(),
            Step::rest(),
            Step::note(7), // No velocity: velocity returns to full.
        ]]);

    assert_eq!(seq.get_output("velocity").unwrap(), 1.0);

    advance_gate(&mut seq);
    assert_eq!(seq.get_output("velocity").unwrap(), 0.25);

    // Holds, rests, and releases keep the struck velocity: a ringing tail
    // must never see its level jump.
    advance_gate(&mut seq);
    assert_eq!(seq.get_output("velocity").unwrap(), 0.25);
    advance_gate(&mut seq);
    assert_eq!(seq.get_output("velocity").unwrap(), 0.25);

    advance_gate(&mut seq);
    assert_eq!(seq.get_output("velocity").unwrap(), 1.0);
}

/// Regression: the very first step's duration is a default estimate
/// (sample_rate / 2) until the second clock edge measures the real one. At a
/// faster tempo the opening note's gate would overrun the whole first step
/// and swallow the retrigger of a note on step 1 — the sequencer must force
/// a one-sample release edge so consecutive opening notes both strike.
#[test]
fn test_first_step_overrun_still_retriggers_next_note() {
    // sample_rate 1000 -> default step estimate 500 samples; the actual
    // clock runs a step every 100 samples, so the first gate (0.95 * 500)
    // would otherwise stay high straight through the second onset.
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_gate_length(0.95)
        .with_cells(vec![vec![
            Step::note(0),
            Step::note(5),
            Step::rest(),
            Step::rest(),
        ]]);

    let mut rising_edges = 0;
    let mut last_gate = 0.0;
    for sample in 0..400 {
        let clock = if sample % 100 < 50 { 1.0 } else { 0.0 };
        seq.set_input("clock", clock).unwrap();
        seq.process(1);
        let gate = seq.get_output("gate").unwrap();
        if gate > 0.5 && last_gate <= 0.5 {
            rising_edges += 1;
        }
        last_gate = gate;
    }

    assert_eq!(
        rising_edges, 2,
        "both opening notes must produce a rising edge even though the \
         first step's duration was over-estimated"
    );
}

/// Two `next_cell` triggers landing at one sample are two events: they
/// advance two cells.
#[test]
fn two_next_cell_triggers_at_one_sample_advance_two_cells() {
    use crate::control_request::{apply_declared, RtValue};
    let mut seq = CellSequencer::new(1000).with_cells(vec![vec![Step::note(0)]; 3]);
    seq.process(1);
    for _ in 0..2 {
        apply_declared(&mut seq, table::NEXT_CELL, RtValue::F32(1.0)).unwrap();
    }
    seq.process(1);
    assert_eq!(seq.current_cell(), 2);
    assert_eq!(seq.get_control("next_cell").unwrap(), 0.0);
}
