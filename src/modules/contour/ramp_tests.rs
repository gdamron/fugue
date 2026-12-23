//! The ramp's modes, and the exact time loops and ratios keep.

use super::super::clock_follower::ClockFollower;
use super::*;

const PW: [f32; CHANNELS] = [0.25; CHANNELS];

#[test]
fn ad_runs_once_per_trigger_and_rests_at_the_end() {
    let mut ramp = RampGenerator::at_rest();
    let trig = Drive {
        rising: true,
        ..Drive::default()
    };
    ramp.step(
        RampMode::Ad,
        OutputMode::Phase,
        Range::Control,
        0.01,
        &PW,
        trig,
    );
    assert_eq!(ramp.phase(0), 0.0);
    for _ in 0..200 {
        ramp.step(
            RampMode::Ad,
            OutputMode::Phase,
            Range::Control,
            0.01,
            &PW,
            Drive::default(),
        );
    }
    assert_eq!(ramp.phase(0), 1.0);
}

#[test]
fn ar_holds_at_the_top_while_the_gate_is_high() {
    let mut ramp = RampGenerator::at_rest();
    let gate = Drive {
        high: true,
        ..Drive::default()
    };
    for _ in 0..1000 {
        ramp.step(
            RampMode::Ar,
            OutputMode::Phase,
            Range::Control,
            0.01,
            &PW,
            gate,
        );
    }
    assert_eq!(ramp.phase(0), 0.5);
    for _ in 0..1000 {
        ramp.step(
            RampMode::Ar,
            OutputMode::Phase,
            Range::Control,
            0.01,
            &PW,
            Drive::default(),
        );
    }
    assert_eq!(ramp.phase(0), 1.0);
}

#[test]
fn locked_ratios_restart_together_with_the_master() {
    let mut ramp = RampGenerator::default();
    let ratios = [
        Ratio::new(1, 1),
        Ratio::new(1, 2),
        Ratio::new(3, 2),
        Ratio::new(2, 1),
    ];
    ramp.set_next_ratio(ratios);
    let trig = Drive {
        rising: true,
        ..Drive::default()
    };
    ramp.step(
        RampMode::Looping,
        OutputMode::Ratio,
        Range::Control,
        0.01,
        &PW,
        trig,
    );
    // Two master cycles later every output is back at its start.
    for _ in 0..200 {
        ramp.step(
            RampMode::Looping,
            OutputMode::Ratio,
            Range::Control,
            0.01,
            &PW,
            Drive::default(),
        );
    }
    for c in 0..CHANNELS {
        let p = ramp.phase(c);
        assert!(
            !p.is_nan() && !(1e-3..=1.0 - 1e-3).contains(&p),
            "output {c} at {p}"
        );
    }
}

/// A slow loop keeps exact time: after two minutes at 0.15 Hz the
/// master phase is within 1e-9 cycles of the rate times the time (an
/// `f32` phase rounds each step by up to a percent at this rate).
#[test]
fn a_slow_loop_keeps_exact_time() {
    let cycles = 0.15 / 48_000.0;
    let frames = 120 * 48_000u32;
    let mut ramp = RampGenerator::default();
    for _ in 0..frames {
        ramp.step(
            RampMode::Looping,
            OutputMode::Phase,
            Range::Control,
            cycles,
            &PW,
            Drive::default(),
        );
    }
    let exact = (cycles * f64::from(frames)).fract();
    let off = (ramp.master.cycles() - exact).abs();
    assert!(off.min(1.0 - off) < 1e-9, "{off} cycles off");
    assert_eq!(ramp.phase(0), ramp.master.to_f32());
}

/// Free-running audio ratios keep exact time each at its own ratio.
#[test]
fn free_audio_ratios_keep_exact_time() {
    let cycles = 220.0 / 48_000.0;
    let frames = 60 * 48_000u32;
    let ratios = [
        Ratio::new(1, 1),
        Ratio::new(1, 2),
        Ratio::new(3, 2),
        Ratio::new(2, 1),
    ];
    let mut ramp = RampGenerator::default();
    ramp.set_next_ratio(ratios);
    for _ in 0..frames {
        ramp.step(
            RampMode::Looping,
            OutputMode::Ratio,
            Range::Audio,
            cycles,
            &PW,
            Drive::default(),
        );
    }
    for (c, ratio) in ratios.iter().enumerate() {
        let rate = cycles * f64::from(ratio.p) / f64::from(ratio.q);
        let exact = (rate * f64::from(frames)).fract();
        let off = (ramp.free[c].cycles() - exact).abs();
        assert!(off.min(1.0 - off) < 1e-9, "output {c}: {off} cycles off");
    }
}

#[test]
fn a_clocked_envelope_at_half_speed_spans_two_periods() {
    let mut ramp = RampGenerator::at_rest();
    ramp.set_next_ratio([
        Ratio::new(1, 1),
        Ratio::new(1, 2),
        Ratio::new(2, 1),
        Ratio::new(1, 4),
    ]);
    let mut clock = ClockFollower::default();
    let period = 100;
    let mut phases = Vec::new();
    for i in 0..1200 {
        let (_, phase) = clock.step(if i % period < 10 { 1.0 } else { 0.0 });
        let drive = Drive {
            clock: phase,
            ..Drive::default()
        };
        ramp.step(
            RampMode::Ad,
            OutputMode::Ratio,
            Range::Control,
            0.01,
            &PW,
            drive,
        );
        phases.push([ramp.phase(1), ramp.phase(2)]);
    }
    // From a whole number of slow cycles in: half speed rises through
    // two periods, double speed restarts mid-period.
    let at = |i: usize| phases[800 + i];
    assert!(at(50)[0] > 0.2 && at(50)[0] < 0.3, "{:?}", at(50));
    assert!(at(150)[0] > 0.7 && at(150)[0] < 0.8, "{:?}", at(150));
    assert!(at(25)[1] > 0.45 && at(25)[1] < 0.55, "{:?}", at(25));
    assert!(at(75)[1] > 0.45 && at(75)[1] < 0.55, "{:?}", at(75));
}
