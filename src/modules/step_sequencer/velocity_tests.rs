//! The `velocity` output: the latest attack's velocity, moving only on the
//! sample the gate rises.

use super::controls::GRACE_PLACEMENT;
use super::listen::{attacks, every, listen, Heard};
use super::*;
use crate::alloc_counter::allocator_events;
use crate::music::Note;

fn with_velocity(offset: i8, velocity: f32) -> Step {
    Step {
        velocity: Some(velocity),
        ..Step::note(offset)
    }
}

/// Plays `seq` for `samples`, an edge every 100, returning (gate, velocity)
/// per sample.
fn play(seq: &mut StepSequencer, samples: usize) -> Vec<(bool, f32)> {
    let heard = listen(seq, &every(100, samples.div_ceil(100)), samples);
    heard.iter().map(|h| (h.gate, h.velocity)).collect()
}

#[test]
fn a_retriggered_note_takes_its_velocity_as_the_gate_rises_not_on_the_dip() {
    // The first step's gate is over-estimated (no tempo measured yet), so
    // step 1 starts with a one-sample forced release.
    let mut seq = StepSequencer::new(1000)
        .with_step_count(2)
        .with_gate_length(0.95)
        .with_pattern(vec![with_velocity(0, 0.4), with_velocity(5, 0.9)]);
    let heard = play(&mut seq, 200);
    assert_eq!(heard[0], (true, 0.4));
    assert_eq!(heard[100], (false, 0.4), "the dip keeps the old velocity");
    assert_eq!(
        heard[101],
        (true, 0.9),
        "the new one arrives as the gate rises"
    );
}

#[test]
fn a_cut_short_on_beat_principal_leaves_the_held_note_its_own_velocity() {
    // The edge into the held step arrives while step 1's on-beat grace is
    // still in its release gap: the principal never sounds, and the held
    // step resumes step 0's note, which keeps step 0's velocity.
    let mut seq = StepSequencer::new(1000)
        .with_step_count(3)
        .with_pattern(vec![
            with_velocity(0, 0.3),
            Step {
                velocity: Some(0.9),
                ..Step::note_with_grace(7, &[2])
            },
            Step::held(),
        ]);
    seq.set(GRACE_PLACEMENT, RtValue::U32(1));
    let heard = listen(&mut seq, &[0, 100, 145], 160);
    let root = Heard {
        frequency: Note::new(DEFAULT_ROOT_NOTE).frequency(),
        gate: true,
        velocity: 0.3,
    };
    assert_eq!(heard[0], root);
    assert_eq!(heard[101].velocity, 0.9 * 0.8, "the grace, past the dip");
    assert!(!heard[144].gate, "the grace's release gap");
    let resumed = attacks(&heard, 145..160)[0];
    assert_eq!(heard[resumed], root);
}

#[test]
fn reset_and_a_finished_one_shot_keep_the_last_velocity() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(2)
        .with_one_shot(true)
        .with_pattern(vec![with_velocity(0, 0.6), with_velocity(2, 0.2)]);
    let heard = play(&mut seq, 300);
    assert_eq!(heard[150].1, 0.2);
    assert_eq!(heard[299], (false, 0.2), "ended, the last attack's");
    seq.set_input("reset", 1.0).unwrap();
    seq.process(1);
    assert_eq!(
        seq.get_output("velocity").unwrap(),
        0.2,
        "until a note strikes"
    );
}

#[test]
fn a_silent_step_strikes_at_zero() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(1)
        .with_pattern(vec![with_velocity(0, 0.0)]);
    assert_eq!(play(&mut seq, 1)[0], (true, 0.0));
}

#[test]
fn the_velocity_block_matches_the_port() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(1)
        .with_pattern(vec![with_velocity(0, 0.7)]);
    seq.set_input("clock", 1.0).unwrap();
    seq.process(4);
    let index = seq.outputs().iter().position(|&port| port == "velocity");
    assert_eq!(&seq.output_block(index.unwrap())[..4], &[0.7; 4]);
}

#[test]
fn playing_velocities_and_grace_notes_neither_allocates_nor_frees() {
    let mut seq = StepSequencer::new(1000)
        .with_step_count(3)
        .with_pattern(vec![
            with_velocity(0, 0.5),
            Step {
                velocity: Some(0.9),
                ..Step::note_with_grace(7, &[2, 4])
            },
            Step::note_with_grace(5, &[3]),
        ]);
    for on_beat in [0, 1] {
        seq.set(GRACE_PLACEMENT, RtValue::U32(on_beat));
        let ((), allocs, frees) = allocator_events(|| {
            for n in 0..1200 {
                let clock = if n % 100 < 50 { 1.0 } else { 0.0 };
                seq.set_input("clock", clock).unwrap();
                seq.process(1);
            }
        });
        assert_eq!((allocs, frees), (0, 0));
    }
}

/// A loud downbeat and soft notes, in a pattern longer than the bar of four
/// steps: `reset` cuts it on the sample of every fourth clock edge, which
/// comes a sample early. The gate is high up to that edge, by a full gate or a
/// tie over it.
#[test]
fn a_bar_reset_on_the_beat_strikes_its_downbeat() {
    for tied in [false, true] {
        let mut pattern = vec![with_velocity(3, 0.3); 8];
        pattern[0] = with_velocity(0, 1.0);
        if tied {
            pattern[4] = Step::held();
        }
        let mut seq = StepSequencer::new(1000)
            .with_step_count(8)
            .with_gate_length(if tied { 0.5 } else { 1.0 })
            .with_pattern(pattern);
        let mut heard = Vec::new();
        for n in 0..1500 {
            let (bar, at) = (n / 399, n % 399);
            seq.set_input("clock", f32::from(at % 100 < 50)).unwrap();
            seq.set_input("reset", f32::from(bar > 0 && at < 50))
                .unwrap();
            seq.process(1);
            heard.push((
                seq.get_output("gate").unwrap(),
                seq.get_output("velocity").unwrap(),
            ));
        }
        for bar in [399, 798, 1197] {
            let struck = [(1.0, 0.3), (0.0, 0.3), (1.0, 1.0)];
            assert_eq!(heard[bar - 1..bar + 2], struck, "tied {tied}, at {bar}");
        }
    }
}
