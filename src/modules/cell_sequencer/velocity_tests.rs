//! The `velocity` output moves only on the sample the gate rises.

use super::*;
use crate::modules::step_sequencer::listen::{every, listen};

fn with_velocity(offset: i8, velocity: f32, gate_length: Option<f32>) -> Step {
    Step {
        velocity: Some(velocity),
        gate_length,
        ..Step::note(offset)
    }
}

/// Plays `cell` for `samples` at 1000 Hz, an edge every 100, returning
/// (gate, velocity) per sample.
fn play(cell: Vec<Step>, samples: usize) -> Vec<(bool, f32)> {
    let mut seq = CellSequencer::new(1000)
        .with_step_count(cell.len())
        .with_cells(vec![cell]);
    let heard = listen(&mut seq, &every(100, samples.div_ceil(100)), samples);
    heard.iter().map(|h| (h.gate, h.velocity)).collect()
}

#[test]
fn a_step_whose_gate_never_opens_leaves_the_velocity_of_the_tail() {
    let heard = play(
        vec![
            with_velocity(0, 0.15, Some(0.5)),
            with_velocity(0, 1.0, Some(0.0)),
            with_velocity(0, 0.6, Some(0.5)),
        ],
        300,
    );
    assert!(heard[100..200].iter().all(|&(gate, _)| !gate));
    assert!(heard[..200].iter().all(|&(_, velocity)| velocity == 0.15));
    assert_eq!(heard[200], (true, 0.6), "the next note struck");
}

#[test]
fn a_retriggered_note_takes_its_velocity_as_the_gate_rises_not_on_the_dip() {
    // The first step's gate is over-estimated (no tempo measured yet), so
    // step 1 starts with a one-sample forced release.
    let heard = play(
        vec![
            with_velocity(0, 0.4, Some(0.95)),
            with_velocity(5, 0.9, Some(0.95)),
        ],
        200,
    );
    assert_eq!(heard[99], (true, 0.4));
    assert_eq!(heard[100], (false, 0.4), "the dip keeps the old velocity");
    assert_eq!(heard[101], (true, 0.9));
}

/// A loud downbeat and soft notes, in a cell longer than the bar of four
/// steps: `reset` or `next_cell` cuts it on the sample of every fourth clock
/// edge, which comes a sample early. The gate is high up to that edge, by a
/// full gate or a tie over it.
#[test]
fn a_bar_cut_on_the_beat_strikes_its_downbeat() {
    for (cut, tied) in [
        ("reset", false),
        ("reset", true),
        ("next_cell", false),
        ("next_cell", true),
    ] {
        let mut cell = vec![with_velocity(3, 0.3, None); 8];
        cell[0] = with_velocity(0, 1.0, None);
        if tied {
            cell[4] = Step::held();
        }
        let mut seq = CellSequencer::new(1000)
            .with_step_count(8)
            .with_gate_length(if tied { 0.5 } else { 1.0 })
            .with_cells(vec![cell.clone(), cell]);
        let mut heard = Vec::new();
        for n in 0..1500 {
            let (bar, at) = (n / 399, n % 399);
            seq.set_input("clock", f32::from(at % 100 < 50)).unwrap();
            seq.set_input(cut, f32::from(bar > 0 && at < 50)).unwrap();
            seq.process(1);
            heard.push((
                seq.get_output("gate").unwrap(),
                seq.get_output("velocity").unwrap(),
            ));
        }
        for bar in [399, 798, 1197] {
            let struck = [(1.0, 0.3), (0.0, 0.3), (1.0, 1.0)];
            assert_eq!(
                heard[bar - 1..bar + 2],
                struck,
                "{cut}, tied {tied}, at {bar}"
            );
        }
    }
}
