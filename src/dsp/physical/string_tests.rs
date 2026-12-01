use super::*;
use crate::test_support::tone::cents_from;

const RATE: u32 = 48_000;

fn settings(dispersion: f32) -> StringSettings {
    StringSettings {
        dispersion,
        brightness: 0.5,
        damping: 0.8,
        position: 0.3,
    }
}

/// Plucks `string` with an impulse and returns `frames` of its sound.
fn pluck(string: &mut KarplusString, settings: &StringSettings, frames: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames);
    for b in 0..frames / 24 {
        let mut input = [0.0f32; 24];
        if b == 0 {
            input[0] = 1.0;
        }
        let (mut o, mut a) = ([0.0f32; 24], [0.0f32; 24]);
        string.process(settings, &input, &mut o, &mut a);
        out.extend_from_slice(&o);
    }
    out
}

/// How far, in cents, the pitch of `x` lies from `hz`.
fn spectral_cents(x: &[f32], hz: f32) -> f32 {
    cents_from(x, RATE, hz, -60.0, 300.0)
}

/// A stiff string is kept in tune: the stiffness allpass's delay at the
/// fundamental is taken out of the main delay, short loops included. (Past
/// 0.75 the string's delay wobbles on purpose, so its pitch does too.)
#[test]
fn a_stiff_string_stays_in_tune() {
    for dispersion in [0.3f32, 0.5, 0.7] {
        for hz in [110.0f32, 440.0, 3_000.0] {
            let mut string = KarplusString::new(RATE, true, 1);
            string.glide_to(hz / RATE as f32, 1.0);
            let x = pluck(&mut string, &settings(dispersion), RATE as usize / 2);
            let cents = spectral_cents(&x[2400..], hz);
            assert!(
                cents.abs() < 3.0,
                "dispersion {dispersion} at {hz} Hz: {cents} cents"
            );
        }
    }
}

/// A curved bridge puts a DC blocker in the loop, whose phase leads most
/// on low notes; the main delay takes the lead up, so they are not sharp.
#[test]
fn a_string_with_a_curved_bridge_stays_in_tune() {
    for dispersion in [-1.0f32, -0.5, -0.1] {
        for hz in [30.0f32, 41.2, 110.0, 440.0] {
            let mut string = KarplusString::new(RATE, true, 1);
            string.glide_to(hz / RATE as f32, 1.0);
            let x = pluck(&mut string, &settings(dispersion), RATE as usize);
            let cents = spectral_cents(&x[4800..], hz);
            assert!(
                cents.abs() < 3.0,
                "dispersion {dispersion} at {hz} Hz: {cents} cents"
            );
        }
    }
}

/// Asked for a pitch under the lowest the line holds, a buzzing string
/// plays the lowest: the bridge's lead is worked out for the pitch the
/// loop plays, where the one asked for would run the read off the line's
/// end and leave the string a tone flat. (So low and so buzzing, the note
/// lasts a few periods, and its pitch reads no closer than this.)
#[test]
fn a_buzzing_string_under_the_lowest_pitch_holds_the_lowest() {
    let lowest = 1.0 / (PERIOD_SECONDS * RATE as f32).ceil();
    let mut string = KarplusString::new(RATE, true, 1);
    string.glide_to(0.5 * lowest, 1.0);
    let x = pluck(&mut string, &settings(-1.0), 2 * RATE as usize);
    let cents = spectral_cents(&x[4800..], lowest * RATE as f32);
    assert!(cents.abs() < 20.0, "{cents} cents from the lowest pitch");
}

/// A plain string plays at its pitch, the loop filter's delay included:
/// on a high note the filter's cutoff stops short of half the rate, and
/// the line is shortened for where the filter stops, not where it was
/// asked to go.
#[test]
fn a_plain_string_plays_at_its_pitch() {
    for hz in [110.0f32, 440.0, 1_760.0, 2_093.0, 3_136.0] {
        let mut string = KarplusString::new(RATE, false, 1);
        string.glide_to(hz / RATE as f32, 1.0);
        let x = pluck(&mut string, &settings(0.0), RATE as usize / 2);
        let cents = spectral_cents(&x[2400..], hz);
        assert!(cents.abs() < 1.0, "{hz} Hz: {cents} cents");
    }
}

/// A silent string starts at its settings: plucked after a reset it
/// sounds exactly as a new one does, where gliding from the settings it
/// was reset with would fade the pluck in.
#[test]
fn a_reset_string_plays_as_a_new_one_does() {
    let play = |string: &mut KarplusString| {
        string.glide_to(2_093.0 / RATE as f32, 1.0);
        pluck(string, &settings(0.0), 2400)
    };
    let new = play(&mut KarplusString::new(RATE, true, 1));
    assert!(new[..24].iter().any(|s| s.abs() > 0.5), "{:?}", &new[..4]);
    let mut string = KarplusString::new(RATE, true, 1);
    string.glide_to(110.0 / RATE as f32, 1.0);
    pluck(&mut string, &settings(-0.5), 2400);
    string.reset();
    assert_eq!(play(&mut string), new);
}

/// The stiffness correction moves smoothly as a loop shortens past the
/// point where its allpass, held at its shortest, delays the fundamental
/// more than half a period (a loop of 8 samples, about 6 kHz).
#[test]
fn the_stiffness_correction_is_continuous_for_short_loops() {
    let string = KarplusString::new(RATE, true, 1);
    let mut last = None;
    // Loops of 5 to 9 samples, where the allpass stays at its shortest
    // length, so the correction has no whole-sample steps of its own.
    for step in 0..=40 {
        let delay = 5.0 + step as f32 * 0.1;
        let excess = string.allpass_excess_at(1.0 / delay, delay, 0.7);
        if let Some(previous) = last {
            let jump: f32 = excess - previous;
            assert!(jump.abs() < 0.5, "jumps {jump} at a loop of {delay}");
        }
        last = Some(excess);
    }
}

/// A reset string is silent at once, with no allocation needed.
#[test]
fn reset_silences_the_string() {
    for dispersion in [-0.5f32, 0.0, 0.5] {
        let mut string = KarplusString::new(RATE, true, 2);
        pluck(&mut string, &settings(dispersion), 4800);
        string.reset();
        let (mut o, mut a) = ([0.0f32; 24], [0.0f32; 24]);
        let level = string.process(&settings(dispersion), &[0.0; 24], &mut o, &mut a);
        assert_eq!(level, 0.0);
        assert!(o.iter().chain(a.iter()).all(|s| *s == 0.0));
    }
}

/// Stiffness and the buzzing bridge stay bounded and finite.
#[test]
fn every_dispersion_stays_bounded() {
    for dispersion in [-1.0f32, -0.2, 0.2, 1.0] {
        let mut string = KarplusString::new(RATE, true, 3);
        string.glide_to(55.0 / RATE as f32, 1.0);
        let x = pluck(&mut string, &settings(dispersion), RATE as usize);
        assert!(
            x.iter().all(|s| s.is_finite() && s.abs() < 4.0),
            "{dispersion}"
        );
    }
}
