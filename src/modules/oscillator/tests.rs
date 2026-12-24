use super::*;
use crate::MAX_BLOCK;

#[test]
fn test_fast_sine_cardinal_points() {
    let epsilon = 0.000_001;

    assert!(fast_sine(0.0).abs() < epsilon);
    assert!((fast_sine(0.25) - 1.0).abs() < epsilon);
    assert!(fast_sine(0.5).abs() < epsilon);
    assert!((fast_sine(0.75) + 1.0).abs() < epsilon);
}

#[test]
fn test_fast_sine_matches_reference_with_bounded_error() {
    let max_error = (0..1024)
        .map(|i| {
            let phase = i as f32 / 1024.0;
            (fast_sine(phase) - (phase * 2.0 * PI).sin()).abs()
        })
        .fold(0.0, f32::max);

    assert!(
        max_error < 0.001_3,
        "max sine approximation error {max_error}"
    );
}

#[test]
fn test_fast_sine_has_no_half_cycle_discontinuity() {
    let before = fast_sine(0.5 - 0.000_1);
    let at = fast_sine(0.5);
    let after = fast_sine(0.5 + 0.000_1);

    assert!(before.abs() < 0.001);
    assert!(at.abs() < 0.000_001);
    assert!(after.abs() < 0.001);
}

#[test]
fn a_frequency_signal_overrides_the_control_while_connected() {
    let mut osc = Oscillator::new(48_000, OscillatorType::Sawtooth).with_frequency(12_000.0);
    osc.set_input("frequency", 6_000.0).unwrap();
    osc.process(2);
    assert_eq!(&osc.output_block(0)[..2], &[-1.0, -0.75]);

    osc.set_input_connected(0, false);
    osc.process(2);
    assert_eq!(&osc.output_block(0)[..2], &[-0.5, 0.0]);
}

/// At depth `d`, a modulator of 1 leaves the level whole, -1 takes `d` of
/// it away, and 0 lands halfway.
#[test]
fn amplitude_mod_scales_the_level_by_its_depth() {
    for (depth, expected) in [
        (0.0, [1.0, 1.0, 1.0]),
        (0.5, [1.0, 0.75, 0.5]),
        (1.0, [1.0, 0.5, 0.0]),
    ] {
        let mut osc = Oscillator::new(48_000, OscillatorType::Square).with_frequency(20.0);
        osc.set_control("amplitude_mod_depth", depth).unwrap();
        osc.input_block_mut(2)[..3].copy_from_slice(&[1.0, 0.0, -1.0]);
        osc.process(3);
        assert_eq!(&osc.output_block(0)[..3], &expected, "depth {depth}");
    }
}

/// Moving on over a rest plays what processing it would have, whether the
/// pitch comes from the control, a signal or FM.
#[test]
fn advancing_over_a_rest_is_playing_it() {
    for (signal, depth) in [(None, 0.0), (Some(330.0), 0.0), (Some(330.0), 200.0)] {
        let build = || {
            let mut osc = Oscillator::new(48_000, OscillatorType::Sawtooth).with_frequency(220.0);
            osc.set_control("frequency_mod_depth", depth).unwrap();
            if let Some(hz) = signal {
                osc.set_input("frequency", hz).unwrap();
            }
            osc.set_input("frequency_mod", 0.5).unwrap();
            osc.process(MAX_BLOCK);
            osc
        };
        let (mut played, mut moved) = (build(), build());
        for _ in 0..50 {
            played.process(MAX_BLOCK);
        }
        moved.advance(50 * MAX_BLOCK as u64);
        played.process(MAX_BLOCK);
        moved.process(MAX_BLOCK);
        assert_eq!(played.output_block(0), moved.output_block(0));
    }
}

#[test]
fn through_zero_fm_keeps_every_waveform_in_range() {
    let sample_rate = 48_000;
    for osc_type in [
        OscillatorType::Sine,
        OscillatorType::Square,
        OscillatorType::Sawtooth,
        OscillatorType::Triangle,
    ] {
        // 1 kHz of FM depth around 220 Hz swings the frequency from
        // -780 Hz to 1220 Hz, through zero twice per modulator cycle.
        let mut osc = Oscillator::new(sample_rate, osc_type).with_frequency(220.0);
        osc.set_control("frequency_mod_depth", 1_000.0).unwrap();
        let mut modulator_phase = 0.0f32;
        for block in 0..200 {
            let fm = osc.input_block_mut(1);
            for value in fm.iter_mut() {
                *value = (modulator_phase * 2.0 * PI).sin();
                modulator_phase = (modulator_phase + 3.0 / sample_rate as f32).fract();
            }
            osc.process(MAX_BLOCK);
            for (i, &sample) in osc.output_block(0)[..MAX_BLOCK].iter().enumerate() {
                // `fast_sine` rounds a hair past its peak (1.0000001).
                assert!(
                    sample.abs() <= 1.0 + 1e-6,
                    "{osc_type:?} block {block} frame {i}: {sample}"
                );
            }
            assert!((0.0..=1.0).contains(&osc.phase), "phase {}", osc.phase);
        }
    }
}

#[test]
fn negative_frequency_runs_the_saw_backwards_in_range() {
    let sample_rate = 48_000;
    let mut osc = Oscillator::new(sample_rate, OscillatorType::Sawtooth).with_frequency(0.0);
    osc.set_control("frequency_mod_depth", sample_rate as f32 / 8.0)
        .unwrap();
    osc.input_block_mut(1)[..4].fill(-1.0);

    osc.process(4);

    // Each step moves the phase back an eighth of a cycle from 0.
    assert_eq!(&osc.output_block(0)[..4], &[-1.0, 0.75, 0.5, 0.25]);
}

/// A steady saw keeps exact time: after a minute its phase is within
/// 1e-9 cycles of the frequency times the time (an `f32` accumulator
/// was about 0.03 cycles off).
#[test]
fn a_steady_oscillator_keeps_exact_time() {
    let sample_rate = 48_000;
    let mut osc = Oscillator::new(sample_rate, OscillatorType::Sawtooth).with_frequency(220.0);
    let blocks = 60 * sample_rate as usize / MAX_BLOCK;
    for _ in 0..blocks {
        osc.process(MAX_BLOCK);
    }
    let frames = blocks * MAX_BLOCK;
    let exact = (220.0 * frames as f64 / f64::from(sample_rate)).fract();
    let off = (osc.exact.cycles() - exact).abs();
    assert!(off.min(1.0 - off) < 1e-9, "{off} cycles off");
}

/// A frequency signal and FM step the phase sample by sample; at a
/// steady value they land exactly where the control's block step
/// does.
#[test]
fn a_signal_steps_the_phase_as_the_control_does() {
    let sample_rate = 48_000;
    let mut by_control =
        Oscillator::new(sample_rate, OscillatorType::Sawtooth).with_frequency(330.0);
    let mut by_signal = Oscillator::new(sample_rate, OscillatorType::Sawtooth);
    by_signal.set_input_connected(0, true);
    let mut by_fm = Oscillator::new(sample_rate, OscillatorType::Sawtooth).with_frequency(0.0);
    by_fm.set_control("frequency_mod_depth", 330.0).unwrap();
    for _ in 0..100 {
        by_signal.input_block_mut(0).fill(330.0);
        by_fm.input_block_mut(1).fill(1.0);
        for osc in [&mut by_control, &mut by_signal, &mut by_fm] {
            osc.process(MAX_BLOCK);
        }
    }
    assert_eq!(by_signal.exact, by_control.exact);
    assert_eq!(by_fm.exact, by_control.exact);
}

/// A non-finite frequency for a sample holds the phase rather than
/// losing it: the oscillator carries on once the signal is sane.
#[test]
fn a_non_finite_frequency_holds_the_phase() {
    let mut osc = Oscillator::new(48_000, OscillatorType::Sawtooth);
    osc.set_input_connected(0, true);
    let frequency = osc.input_block_mut(0);
    frequency[..4].copy_from_slice(&[12_000.0, f32::NAN, f32::INFINITY, 12_000.0]);
    osc.process(4);
    assert_eq!(&osc.output_block(0)[..4], &[-1.0, -0.5, -0.5, -0.5]);
    assert_eq!(osc.phase, 0.5);
}

#[test]
fn test_connected_frequency_remains_audio_rate() {
    let sample_rate = 44_100;
    let mut osc = Oscillator::new(sample_rate, OscillatorType::Sawtooth);
    let frequency = osc.input_block_mut(0);
    frequency[..3].copy_from_slice(&[0.0, sample_rate as f32 / 4.0, 0.0]);
    osc.set_input_connected(0, true);

    osc.process(3);

    assert_eq!(&osc.output_block(0)[..3], &[-1.0, -1.0, -0.5]);
}
