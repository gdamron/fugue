use super::*;

const SAMPLE_RATE: f64 = 48_000.0;
const TEN_MINUTES: u64 = 600 * 48_000;

#[test]
fn a_step_wraps_into_one_cycle_either_way() {
    assert_eq!(PhaseStep::from_cycles(0.25).cycles(), 0.25);
    assert_eq!(PhaseStep::from_cycles(1.25), PhaseStep::from_cycles(0.25));
    assert_eq!(PhaseStep::from_cycles(-0.75), PhaseStep::from_cycles(0.25));
    assert_eq!(PhaseStep::from_cycles(-0.125).cycles(), -0.125);
    assert_eq!(PhaseStep::from_cycles(3.0), PhaseStep::ZERO);
    // Far past a cycle, only the fraction is kept: no saturation.
    assert_eq!(
        PhaseStep::from_cycles(1_000_000.375).cycles(),
        PhaseStep::from_cycles(0.375).cycles()
    );
}

/// Half a cycle is where a step stops fitting the fast path: either side
/// of it, and either way round, wraps the same.
#[test]
fn half_a_cycle_either_way_is_the_same_step() {
    let half = PhaseStep::from_cycles(0.5);
    assert_eq!(PhaseStep::from_cycles(-0.5), half);
    assert_eq!(PhaseStep::from_cycles(1.5), half);
    assert_eq!(half.times(2), PhaseStep::ZERO);
    let below = 0.5 - f64::EPSILON / 2.0;
    let mut phase = Phase::ZERO;
    phase.advance(PhaseStep::from_cycles(below));
    assert_eq!(phase.cycles(), below);
    let mut back = Phase::ZERO;
    back.advance(PhaseStep::from_cycles(-below));
    assert_eq!(back.cycles(), 1.0 - below);
}

#[test]
fn a_non_finite_step_does_not_move() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(PhaseStep::from_cycles(value), PhaseStep::ZERO);
        assert_eq!(Phase::from_cycles(value), Phase::ZERO);
    }
}

#[test]
fn a_tiny_negative_phase_wraps_to_just_short_of_the_end() {
    assert_eq!(Phase::from_cycles(-0.25).cycles(), 0.75);
    let phase = Phase::from_cycles(-1.0 - f64::EPSILON);
    assert!(phase.cycles() > 0.999_999 && phase.cycles() < 1.0);
    assert!(phase.to_f32() < 1.0);
    let mut start = Phase::ZERO;
    start.advance(PhaseStep::from_cycles(-1e-12));
    assert!(start.cycles() > 0.999_999 && start.cycles() < 1.0);
    assert!(start.to_f32() < 1.0);
}

#[test]
fn readings_stay_below_a_whole_cycle() {
    let last = Phase(u64::MAX);
    assert!(last.cycles() < 1.0);
    assert!(last.to_f32() < 1.0);
    assert_eq!(Phase::ZERO.cycles(), 0.0);
}

#[test]
fn a_negative_step_runs_backwards() {
    let mut phase = Phase::ZERO;
    let back = PhaseStep::from_cycles(-0.125);
    let read: Vec<f32> = (0..4)
        .map(|_| {
            phase.advance(back);
            phase.to_f32()
        })
        .collect();
    assert_eq!(read, [0.875, 0.75, 0.625, 0.5]);
}

#[test]
fn passing_the_end_is_reported_going_forward() {
    let mut phase = Phase::from_cycles(0.75);
    let step = PhaseStep::from_cycles(0.2);
    assert!(!phase.advance_past_end(step));
    assert!(phase.advance_past_end(step));
    assert!((phase.cycles() - 0.15).abs() < 1e-15);
}

/// Ten minutes of steps one at a time land within 1e-9 cycles of the
/// exact phase, at audio and LFO rates alike.
#[test]
fn ten_minutes_of_steps_keep_exact_time() {
    for frequency in [220.0, 0.15, 0.001, 19_999.0] {
        let step = PhaseStep::per_sample(frequency, SAMPLE_RATE);
        let mut phase = Phase::ZERO;
        for _ in 0..TEN_MINUTES {
            phase.advance(step);
        }
        let exact = (frequency * TEN_MINUTES as f64 / SAMPLE_RATE).fract();
        let off = (phase.cycles() - exact).abs();
        assert!(
            off.min(1.0 - off) < 1e-9,
            "{frequency} Hz: {off} cycles off"
        );
    }
}

/// Many steps taken together land exactly where taking them one by one
/// does.
#[test]
fn many_steps_at_once_match_one_at_a_time() {
    let step = PhaseStep::per_sample(220.0, SAMPLE_RATE);
    let mut one_by_one = Phase::from_cycles(0.3);
    let start = one_by_one;
    for _ in 0..100_003 {
        one_by_one.advance(step);
    }
    assert_eq!(start.plus(step.times(100_003)), one_by_one);
}
