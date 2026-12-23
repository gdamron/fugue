//! One-shot playback: the bank plays through once, then rests until re-armed.

use super::tests::{advance_gate, pulse};
use super::*;

#[test]
fn test_one_shot_plays_bank_through_and_fires_end() {
    // Three cells x 2 steps: one_shot concatenates them into one sequence.
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(4), Step::note(5)],
            vec![Step::note(7), Step::note(9)],
        ])
        .with_one_shot(true);

    let expected_cells = [0.0, 0.0, 1.0, 1.0, 2.0, 2.0];
    for (i, expected_cell) in expected_cells.iter().enumerate() {
        advance_gate(&mut seq);
        assert_eq!(
            seq.get_output("cell").unwrap(),
            *expected_cell,
            "cell at clock {}",
            i
        );
        assert_eq!(
            seq.get_output("ended").unwrap(),
            0.0,
            "end low at clock {}",
            i
        );
        assert!(seq.get_output("frequency").unwrap() > 0.0);
    }

    // Next clock edge completes the final step of the final cell.
    advance_gate(&mut seq);
    assert_eq!(
        seq.get_output("ended").unwrap(),
        1.0,
        "end fires at bank completion"
    );
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);

    // Latched; further clocks ignored.
    for _ in 0..3 {
        advance_gate(&mut seq);
        assert_eq!(seq.get_output("ended").unwrap(), 1.0);
        assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    }
}

#[test]
fn test_one_shot_reset_rearms_current_cell() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(4), Step::note(5)],
        ])
        .with_one_shot(true);

    for _ in 0..5 {
        advance_gate(&mut seq);
    }
    assert_eq!(seq.get_output("ended").unwrap(), 1.0);

    // Reset clears the latch; playback resumes in the final cell.
    pulse(&mut seq, "reset");
    assert_eq!(seq.get_output("ended").unwrap(), 0.0);
    advance_gate(&mut seq);
    assert!(seq.get_output("frequency").unwrap() > 0.0);
    assert_eq!(seq.get_output("cell").unwrap(), 1.0);
}

#[test]
fn test_one_shot_explicit_selection_rearms_and_restarts() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(4), Step::note(5)],
        ])
        .with_one_shot(true);

    for _ in 0..5 {
        advance_gate(&mut seq);
    }
    assert_eq!(seq.get_output("ended").unwrap(), 1.0);

    // Selecting cell 0 re-arms even with wait_for_cycle_end semantics (no
    // cycle is running while finished).
    seq.set_control("select_cell", 0.0).unwrap();
    seq.process(1);
    assert_eq!(seq.get_output("ended").unwrap(), 0.0, "selection re-arms");

    // Selection primes step 0 immediately (as with live cell switches), so
    // the first clock advances to step 1; the bank then plays through and
    // ends again.
    for expected_cell in [0.0, 1.0, 1.0] {
        advance_gate(&mut seq);
        assert_eq!(seq.get_output("cell").unwrap(), expected_cell);
    }
    advance_gate(&mut seq);
    assert_eq!(
        seq.get_output("ended").unwrap(),
        1.0,
        "second playthrough ends"
    );
}

#[test]
fn test_one_shot_pending_command_overrides_auto_advance() {
    let mut seq = CellSequencer::new(44_100)
        .with_step_count(2)
        .with_wait_for_cycle_end(true)
        .with_cells(vec![
            vec![Step::note(0), Step::note(2)],
            vec![Step::note(4), Step::note(5)],
            vec![Step::note(7), Step::note(9)],
        ])
        .with_one_shot(true);

    advance_gate(&mut seq); // cell 0 step 0

    // Request a jump straight to cell 2; it defers to the cycle end and must
    // win over the one_shot auto-advance to cell 1.
    seq.set_control("select_cell", 2.0).unwrap();
    advance_gate(&mut seq); // cell 0 step 1
    advance_gate(&mut seq); // cycle end: pending jump applies
    assert_eq!(seq.get_output("cell").unwrap(), 2.0);
    assert_eq!(seq.get_output("ended").unwrap(), 0.0);

    // Cell 2 is the last cell; the bank ends after it.
    advance_gate(&mut seq);
    advance_gate(&mut seq);
    assert_eq!(seq.get_output("ended").unwrap(), 1.0);
}
