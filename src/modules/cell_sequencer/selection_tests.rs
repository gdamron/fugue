//! Selecting cells through the inputs, and cells and banks with nothing in
//! them.

use super::tests::{advance_gate, pulse};
use super::*;
use crate::music::Note;

/// `cells` cells of two notes each, the first of cell `c` at offset `4 * c`.
fn sequencer(cells: i8) -> CellSequencer {
    let bank = (0..cells)
        .map(|cell| vec![Step::note(4 * cell), Step::note(4 * cell + 2)])
        .collect();
    CellSequencer::new(1000).with_step_count(2).with_cells(bank)
}

fn sounding(seq: &CellSequencer) -> f32 {
    seq.get_output("frequency").unwrap()
}

/// The pitch of a step at `offset` from the root note.
fn hz(offset: u8) -> f32 {
    Note::new(DEFAULT_ROOT_NOTE + offset).frequency()
}

#[test]
fn previous_cell_steps_back_and_wraps_from_the_first() {
    let mut seq = sequencer(3);
    for expected in [2, 1, 0, 2] {
        pulse(&mut seq, "previous_cell");
        assert_eq!(seq.current_cell(), expected);
    }
}

#[test]
fn a_connected_select_cell_input_owns_the_selection() {
    let mut seq = sequencer(3);
    seq.set_input_connected(SELECT_CELL_IN, true);
    for (input, expected) in [(1.4, 1), (1.6, 2), (9.0, 2), (-3.0, 0), (1.0, 1)] {
        seq.set_input("select_cell", input).unwrap();
        seq.process(1);
        assert_eq!(seq.current_cell(), expected, "input {input}");
    }

    seq.set_control("select_cell", 2.0).unwrap();
    seq.process(1);
    assert_eq!(seq.current_cell(), 1, "the input holds its cell");

    seq.set_input_connected(SELECT_CELL_IN, false);
    seq.process(1);
    assert_eq!(seq.current_cell(), 1, "disconnecting selects nothing");
    seq.set_control("select_cell", 0.0).unwrap();
    seq.process(1);
    assert_eq!(seq.current_cell(), 0);
}

#[test]
fn a_reset_silences_the_note_and_returns_to_the_cells_first_step() {
    let mut seq = sequencer(2);
    pulse(&mut seq, "next_cell");
    advance_gate(&mut seq);
    advance_gate(&mut seq);
    assert_eq!((seq.current_cell(), seq.current_step()), (1, 1));
    assert!(seq.get_output("frequency").unwrap() > 0.0);

    pulse(&mut seq, "reset");
    assert_eq!((seq.current_cell(), seq.current_step()), (1, 0));
    assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
    assert_eq!(seq.get_output("gate").unwrap(), 0.0);
}

#[test]
fn an_emptied_bank_falls_silent_and_a_new_one_plays() {
    let mut seq = sequencer(3);
    pulse(&mut seq, "previous_cell");
    advance_gate(&mut seq);
    assert!(seq.get_output("frequency").unwrap() > 0.0);

    let mut seq = seq.with_cells(Vec::new());
    for _ in 0..3 {
        advance_gate(&mut seq);
        assert_eq!(seq.get_output("gate").unwrap(), 0.0);
        assert_eq!(seq.get_output("frequency").unwrap(), 0.0);
        assert_eq!(seq.current_cell(), 0);
    }

    let mut seq = seq.with_cells(vec![vec![Step::note(0); 2]]);
    advance_gate(&mut seq);
    assert!(seq.get_output("frequency").unwrap() > 0.0);
}

#[test]
fn an_empty_cell_lasts_step_count_when_following_cell_lengths() {
    let mut seq = CellSequencer::new(1000)
        .with_step_count(3)
        .with_follow_cell_length(true)
        .with_cells(vec![Vec::new()]);
    for expected in [0, 1, 2, 0] {
        advance_gate(&mut seq);
        assert_eq!(seq.current_step(), expected);
    }
}

/// The clock edge after a reset plays step 0, not step 1, also when both
/// rise together; the edge after that plays step 1.
#[test]
fn the_edge_after_a_reset_plays_the_cells_first_step() {
    for together in [false, true] {
        let mut seq = sequencer(2);
        pulse(&mut seq, "next_cell");
        advance_gate(&mut seq);
        advance_gate(&mut seq);
        seq.set_input("reset", 1.0).unwrap();
        if !together {
            seq.process(1);
        }
        advance_gate(&mut seq);
        seq.set_input("reset", 0.0).unwrap();
        assert_eq!(seq.current_step(), 0, "together: {together}");
        assert_eq!(sounding(&seq), hz(4), "together: {together}");
        advance_gate(&mut seq);
        assert_eq!(seq.current_step(), 1, "together: {together}");
        assert_eq!(sounding(&seq), hz(6), "together: {together}");
    }
}

/// A clock's word on its next step replaces the gap the next edge closes.
#[test]
fn an_expected_step_length_replaces_the_measured_one() {
    let second_gate = |expected: Option<u32>| {
        let mut seq = sequencer(1);
        let mut high = 0;
        for sample in 0..400 {
            if let (100, Some(samples)) = (sample, expected) {
                seq.expect_clock_step(samples);
            }
            let edge = sample == 0 || sample == 100;
            seq.set_input("clock", f32::from(edge)).unwrap();
            seq.process(1);
            high += usize::from(sample >= 100 && seq.get_output("gate").unwrap() > 0.5);
        }
        high
    };
    assert_eq!(second_gate(Some(200)) - second_gate(None), 50);
}
