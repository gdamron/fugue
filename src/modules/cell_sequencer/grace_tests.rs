//! Grace chains, before and on the beat. The sample rate is 1000 Hz, so the
//! default 0.06 s grace is 60 samples.

use super::*;
use crate::factory::ModuleFactory;
use crate::music::Note;

/// Runs `edges` clock edges of `period` samples each, recording
/// (frequency, gate, velocity) per sample.
fn run_grace_clock(seq: &mut CellSequencer, period: usize, edges: usize) -> Vec<(f32, f32, f32)> {
    let mut stream = Vec::with_capacity(period * edges);
    for _ in 0..edges {
        for s in 0..period {
            let gate_in = if s < 2 { 1.0 } else { 0.0 };
            seq.set_input("clock", gate_in).unwrap();
            seq.process(1);
            stream.push((
                seq.get_output("frequency").unwrap(),
                seq.get_output("gate").unwrap(),
                seq.get_output("velocity").unwrap(),
            ));
        }
    }
    stream
}

fn rising_edges(stream: &[(f32, f32, f32)], range: std::ops::Range<usize>) -> Vec<usize> {
    let mut edges = Vec::new();
    for t in range {
        let prev = if t == 0 { 0.0 } else { stream[t - 1].1 };
        if stream[t].1 > 0.5 && prev <= 0.5 {
            edges.push(t);
        }
    }
    edges
}

fn freq_of(offset: i8) -> f32 {
    Note::new((DEFAULT_ROOT_NOTE as i16 + offset as i16) as u8).frequency()
}

#[test]
fn test_grace_before_beat_two_attacks_principal_on_grid() {
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_cells(vec![vec![
            Step::note(0),
            Step::rest(),
            Step::note_with_grace(10, &[8]),
            Step::rest(),
        ]]);

    let stream = run_grace_clock(&mut seq, 200, 4);

    // The grace steals the tail of the rest step; the principal lands
    // exactly on its clock edge (t = 400).
    let onsets = rising_edges(&stream, 300..600);
    assert_eq!(
        onsets.len(),
        2,
        "grace + principal must be two distinct attacks, got {:?}",
        onsets
    );
    let (grace_onset, principal_onset) = (onsets[0], onsets[1]);
    assert_eq!(principal_onset, 400, "principal must stay on the grid");
    assert!(
        (330..360).contains(&grace_onset),
        "grace (60 samples) starts near the tail of the previous step, got {}",
        grace_onset
    );

    // Pitches: the grace sounds its own offset, then the principal's.
    assert!((stream[grace_onset].0 - freq_of(8)).abs() < 0.01);
    assert!((stream[principal_onset + 5].0 - freq_of(10)).abs() < 0.01);

    // A real multi-sample release gap separates grace from principal.
    let gap: Vec<usize> = (grace_onset..principal_onset)
        .filter(|&t| stream[t].1 <= 0.5)
        .collect();
    assert!(
        gap.len() >= 2,
        "grace must release with a real gap before the principal"
    );
}

/// Runs one of the sequencers with a clock edge at each of `edges`, and
/// returns (frequency, gate) per sample.
fn run_edges(seq: &mut dyn Module, edges: &[usize], samples: usize) -> Vec<(f32, bool)> {
    (0..samples)
        .map(|n| {
            seq.set_input("clock", f32::from(edges.contains(&n)))
                .unwrap();
            seq.process(1);
            let frequency = seq.get_output("frequency").unwrap();
            (frequency, seq.get_output("gate").unwrap() > 0.5)
        })
        .collect()
}

/// Both sequencers, playing `pattern`.
fn both(pattern: Vec<Step>) -> [Box<dyn Module>; 2] {
    let count = pattern.len();
    let cell = CellSequencer::new(1000).with_step_count(count);
    let step = crate::modules::StepSequencer::new(1000).with_step_count(count);
    [
        Box::new(cell.with_cells(vec![pattern.clone()])),
        Box::new(step.with_pattern(pattern)),
    ]
}

/// The voice shows the last grace's pitch from its onset to the beat, also
/// when the beat comes later than measured, and never the note before. The
/// note is struck on the beat, also when that is a sample early.
#[test]
fn a_chain_before_the_beat_lasts_until_the_beat() {
    let pattern = vec![
        Step::note(0),
        Step::note(2),
        Step::note_with_grace(10, &[8]),
    ];
    for beat in [399, 400, 401, 430] {
        for mut seq in both(pattern.clone()) {
            let heard = run_edges(&mut *seq, &[0, 200, beat], 500);
            assert_eq!(heard[339].0, freq_of(2), "{}", seq.name());
            for (n, &(frequency, _)) in heard.iter().enumerate().take(beat).skip(340) {
                assert_eq!(frequency, freq_of(8), "{} at {n}", seq.name());
            }
            assert!(
                heard[340].1 && !heard[beat - 1].1,
                "a release before the beat"
            );
            assert_eq!(heard[beat], (freq_of(10), true), "{}", seq.name());
        }
    }
}

/// Chains long enough to fill a step between them, one on its beat and the
/// next before the beat after, leave the note between them no room: it does
/// not sound for a sample at the end of the second.
#[test]
fn a_chain_before_the_beat_hides_a_note_with_no_room() {
    let pattern = vec![
        Step::note_with_grace(0, &[4]),
        Step::note_with_grace(10, &[8]),
    ];
    for beat in [600, 602] {
        for mut seq in both(pattern.clone()) {
            seq.set_control("grace_duration", 0.5).unwrap();
            // The first edge measures nothing; from the reset on, step 0's
            // chain fills the half of the step before the second chain.
            let mut heard = Vec::new();
            for n in 0..700 {
                let edge = [0, 200, 400, beat].contains(&n);
                seq.set_input("clock", f32::from(edge)).unwrap();
                seq.set_input("reset", f32::from(n == 400)).unwrap();
                seq.process(1);
                heard.push((
                    seq.get_output("frequency").unwrap(),
                    seq.get_output("gate").unwrap(),
                    0.0,
                ));
            }
            let name = seq.name().to_string();
            assert!(
                heard[400..beat].iter().all(|&(f, _, _)| f != freq_of(0)),
                "{name}"
            );
            assert_eq!(rising_edges(&heard, 401..700), [500, beat], "{name}");
        }
    }
}

/// The placement changes to `on_beat` while a chain is due or sounds before
/// the beat: it is not played again on the beat, and the note is on time. One
/// not yet scheduled plays on the beat.
#[test]
fn a_chain_played_before_the_beat_is_not_played_again_on_it() {
    let pattern = vec![Step::note(0), Step::rest(), Step::note_with_grace(10, &[8])];
    let before = vec![(340, freq_of(8)), (400, freq_of(10))];
    let on_beat = vec![(400, freq_of(8)), (460, freq_of(10))];
    for (changed_at, expected) in [(100, on_beat), (250, before.clone()), (370, before)] {
        for mut seq in both(pattern.clone()) {
            let mut heard = Vec::new();
            for n in 0..600 {
                if n == changed_at {
                    seq.set_control("grace_placement", 1.0).unwrap();
                }
                let edge = [0, 200, 400].contains(&n);
                seq.set_input("clock", f32::from(edge)).unwrap();
                seq.process(1);
                heard.push((
                    seq.get_output("frequency").unwrap(),
                    seq.get_output("gate").unwrap(),
                    0.0,
                ));
            }
            let attacks: Vec<_> = rising_edges(&heard, 300..600)
                .into_iter()
                .map(|n| (n, heard[n].0))
                .collect();
            assert_eq!(attacks, expected, "{} at {changed_at}", seq.name());
        }
    }
}

#[test]
fn test_grace_on_beat_delays_principal() {
    let mut seq = CellSequencer::new(1000)
        .with_grace_on_beat(true)
        .with_cells(vec![vec![
            Step::note(0),
            Step::rest(),
            Step::note_with_grace(10, &[8]),
            Step::rest(),
        ]])
        .with_step_count(4);

    let stream = run_grace_clock(&mut seq, 200, 4);

    // The chain starts at the decorated step's edge; the principal follows
    // once the 60-sample grace ends.
    let onsets = rising_edges(&stream, 390..600);
    assert_eq!(onsets.len(), 2, "got {:?}", onsets);
    assert_eq!(onsets[0], 400, "on_beat chain starts at the step edge");
    assert!(
        (455..470).contains(&onsets[1]),
        "principal is delayed by the grace duration, got {}",
        onsets[1]
    );
    assert!((stream[onsets[0]].0 - freq_of(8)).abs() < 0.01);
    assert!((stream[onsets[1] + 5].0 - freq_of(10)).abs() < 0.01);
}

#[test]
fn test_grace_cold_start_falls_back_to_on_beat() {
    // Step 0 has no previous step to steal from: the chain plays from the
    // first edge and the principal follows (still two attacks).
    let mut seq = CellSequencer::new(1000)
        .with_step_count(2)
        .with_cells(vec![vec![Step::note_with_grace(10, &[8]), Step::rest()]]);

    let stream = run_grace_clock(&mut seq, 200, 2);

    let onsets = rising_edges(&stream, 0..200);
    assert_eq!(onsets.len(), 2, "got {:?}", onsets);
    assert_eq!(onsets[0], 0);
    assert!((stream[onsets[0]].0 - freq_of(8)).abs() < 0.01);
    assert!((stream[onsets[1] + 5].0 - freq_of(10)).abs() < 0.01);
}

#[test]
fn test_grace_chain_plays_in_order() {
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_cells(vec![vec![
            Step::note(0),
            Step::rest(),
            Step::note_with_grace(12, &[-24, -12]),
            Step::rest(),
        ]]);

    let stream = run_grace_clock(&mut seq, 200, 4);

    // Two graces clamp to 50 samples each (half the 200-sample step / 2
    // graces), so the chain occupies t = 300..400 ahead of the principal.
    let onsets = rising_edges(&stream, 250..600);
    assert_eq!(onsets.len(), 3, "two graces + principal, got {:?}", onsets);
    assert!((stream[onsets[0]].0 - freq_of(-24)).abs() < 0.01);
    assert!((stream[onsets[1]].0 - freq_of(-12)).abs() < 0.01);
    assert!((stream[onsets[2] + 5].0 - freq_of(12)).abs() < 0.01);
    assert_eq!(onsets[2], 400, "principal stays on the grid");
}

#[test]
fn test_grace_velocity_scales_from_decorated_step() {
    let mut decorated = Step::note_with_grace(10, &[8]);
    decorated.velocity = Some(0.5);
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_cells(vec![vec![
            Step::note(0),
            Step::rest(),
            decorated,
            Step::rest(),
        ]]);

    let stream = run_grace_clock(&mut seq, 200, 4);

    let onsets = rising_edges(&stream, 300..600);
    assert_eq!(onsets.len(), 2);
    // Grace velocity = decorated velocity (0.5) x grace_velocity (0.8).
    assert!((stream[onsets[0] + 5].2 - 0.4).abs() < 1e-6);
    // The principal restores the step's own velocity.
    assert!((stream[onsets[1] + 5].2 - 0.5).abs() < 1e-6);
}

#[test]
fn test_grace_truncated_by_early_edge_principal_wins() {
    // The chain is pre-scheduled against the measured 200-sample step, but
    // the decorated step's edge arrives early (accelerando): the chain is
    // cut short and the principal still retriggers.
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_cells(vec![vec![
            Step::note(0),
            Step::rest(),
            Step::note_with_grace(10, &[8]),
            Step::rest(),
        ]]);

    // Edge 0 at t = 0 (step 0), edge 1 at t = 200 (rest step; the chain is
    // pre-scheduled to start at t = 340 against the measured 200-sample
    // step), then the decorated step's edge arrives early at t = 350 —
    // mid-chain.
    fn drive(seq: &mut CellSequencer, samples: usize, stream: &mut Vec<(f32, f32, f32)>) {
        for s in 0..samples {
            let gate_in = if s < 2 { 1.0 } else { 0.0 };
            seq.set_input("clock", gate_in).unwrap();
            seq.process(1);
            stream.push((
                seq.get_output("frequency").unwrap(),
                seq.get_output("gate").unwrap(),
                seq.get_output("velocity").unwrap(),
            ));
        }
    }
    let mut stream = Vec::new();
    drive(&mut seq, 200, &mut stream);
    drive(&mut seq, 150, &mut stream);
    drive(&mut seq, 150, &mut stream);

    let onsets = rising_edges(&stream, 300..500);
    assert_eq!(onsets.len(), 2, "grace onset + principal, got {:?}", onsets);
    assert!(
        (330..350).contains(&onsets[0]),
        "chain starts as pre-scheduled, got {}",
        onsets[0]
    );
    assert!(
        (350..=352).contains(&onsets[1]),
        "principal must retrigger right at the early edge (after the forced dip), got {}",
        onsets[1]
    );
    assert!((stream[onsets[1] + 5].0 - freq_of(10)).abs() < 0.01);
}

#[test]
fn test_grace_clamps_to_fast_clock() {
    // 40-sample steps: a 60-sample grace shrinks to half a step (20).
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_cells(vec![vec![
            Step::note(0),
            Step::rest(),
            Step::note_with_grace(10, &[8]),
            Step::rest(),
        ]]);

    let stream = run_grace_clock(&mut seq, 40, 4);

    // Edges land at t = 0, 40, 80, 120; the decorated step's edge is t = 80.
    let onsets = rising_edges(&stream, 50..120);
    assert_eq!(onsets.len(), 2, "got {:?}", onsets);
    assert_eq!(onsets[1], 80, "principal stays on the grid");
    assert!(
        onsets[1] - onsets[0] <= 21,
        "chain must clamp inside half a step, got onset {} before principal",
        onsets[0]
    );
    assert!((stream[onsets[0]].0 - freq_of(8)).abs() < 0.01);
}

#[test]
fn test_held_chain_releases_before_grace() {
    let mut seq = CellSequencer::new(1000)
        .with_step_count(4)
        .with_cells(vec![vec![
            Step::note(0),
            Step::held(),
            Step::note_with_grace(7, &[5]),
            Step::rest(),
        ]]);

    let stream = run_grace_clock(&mut seq, 200, 4);

    let onsets = rising_edges(&stream, 250..600);
    assert_eq!(onsets.len(), 2, "grace + principal, got {:?}", onsets);
    let grace_onset = onsets[0];
    // The held step (which would otherwise sustain toward the boundary)
    // must be silent for a real gap before the grace onset.
    assert!(stream[grace_onset - 1].1 <= 0.5);
    assert!(stream[grace_onset - 2].1 <= 0.5);
    assert!((stream[grace_onset].0 - freq_of(5)).abs() < 0.01);
    assert_eq!(onsets[1], 400);
}

#[test]
fn test_grace_controls_round_trip() {
    let mut seq = CellSequencer::new(1000);
    seq.set_control("grace_duration", 0.08).unwrap();
    assert_eq!(seq.get_control("grace_duration").unwrap(), 0.08);
    seq.set_control("grace_velocity", 0.5).unwrap();
    assert_eq!(seq.get_control("grace_velocity").unwrap(), 0.5);
    seq.set_control("grace_placement", 1.0).unwrap();
    assert_eq!(seq.get_control("grace_placement").unwrap(), 1.0);

    // String surface: placement reads before | on_beat.
    let built = CellSequencerFactory.build(1000, &serde_json::json!({}));
    let ctrl = built.unwrap().control_surface.unwrap();
    ctrl.set_control("grace_placement", "on_beat".into())
        .unwrap();
    assert_eq!(
        ctrl.get_control("grace_placement")
            .unwrap()
            .as_string()
            .unwrap(),
        "on_beat"
    );
    assert!(ctrl
        .set_control("grace_placement", "sideways".into())
        .is_err());
    // Duration clamps to its range.
    ctrl.set_control("grace_duration", 10.0_f32.into()).unwrap();
    assert_eq!(
        ctrl.get_control("grace_duration")
            .unwrap()
            .as_number()
            .unwrap(),
        0.2
    );
}
