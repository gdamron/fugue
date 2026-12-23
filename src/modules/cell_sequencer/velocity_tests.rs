//! The `velocity` output moves only on the sample the gate rises.

use super::*;

fn with_velocity(offset: i8, velocity: f32, gate_length: Option<f32>) -> Step {
    Step {
        velocity: Some(velocity),
        gate_length,
        ..Step::note(offset)
    }
}

/// Clocks `cell` at 1000 Hz, an edge every 100 samples, returning
/// (gate, velocity) per sample.
fn play(cell: Vec<Step>, samples: usize) -> Vec<(f32, f32)> {
    let mut seq = CellSequencer::new(1000)
        .with_step_count(cell.len())
        .with_cells(vec![cell]);
    (0..samples)
        .map(|n| {
            seq.set_input("clock", f32::from(n % 100 < 50)).unwrap();
            seq.process(1);
            (
                seq.get_output("gate").unwrap(),
                seq.get_output("velocity").unwrap(),
            )
        })
        .collect()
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
    assert!(heard[100..200].iter().all(|&(gate, _)| gate == 0.0));
    assert!(heard[..200].iter().all(|&(_, velocity)| velocity == 0.15));
    assert_eq!(heard[200], (1.0, 0.6), "the next note struck");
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
    assert_eq!(heard[99], (1.0, 0.4));
    assert_eq!(heard[100], (0.0, 0.4), "the dip keeps the old velocity");
    assert_eq!(heard[101], (1.0, 0.9));
}
