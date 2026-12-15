//! What the strings and the hammer of a key are, by pitch, and how each
//! control moves them.
//!
//! The numbers follow a concert grand's measured from end to end of the
//! keyboard, smoothed: thick, wound bass strings that ring for long and
//! take heavy, soft hammers; thin treble strings that die fast and take
//! light, hard ones. Between the points named here a value is
//! interpolated by key and held flat past the ends, so every pitch in the
//! `frequency` range has a voicing.

use std::f32::consts::TAU;

/// A value by key: `(MIDI key, value)` points, rising in key.
type Curve = &'static [(f32, f32)];

/// How fast a lone string's fundamental falls by itself, in dB a second.
const OWN_LOSS: Curve = &[
    (24.0, 1.6),
    (36.0, 1.4),
    (48.0, 2.2),
    (60.0, 4.5),
    (72.0, 7.5),
    (84.0, 12.0),
    (96.0, 14.0),
    (108.0, 30.0),
];

/// How fast the strings fall when they move together, the bridge taking
/// their motion away, in dB a second (at least the lone string's).
const TOGETHER_LOSS: Curve = &[
    (24.0, 3.2),
    (36.0, 5.0),
    (48.0, 8.0),
    (60.0, 12.0),
    (72.0, 30.0),
    (84.0, 80.0),
    (96.0, 150.0),
    (108.0, 250.0),
];

/// The hammer's mass, in grams.
const MASS: Curve = &[(36.0, 4.9), (60.0, 2.97), (96.0, 2.2)];

/// How fast its felt stiffens as it is squeezed.
const EXPONENT: Curve = &[(36.0, 2.3), (60.0, 2.5), (96.0, 3.0)];

/// The felt's stiffness, in decades of N/mᵖ, voiced soft in the middle.
const FELT: Curve = &[
    (24.0, 8.6),
    (36.0, 9.0),
    (48.0, 8.73),
    (60.0, 9.05),
    (72.0, 9.59),
    (84.0, 10.32),
    (96.0, 11.4),
];

/// The impedance of all the strings a hammer meets together, in N·s/m:
/// what it pushes against, whatever their number (a piano's two wound
/// strings in the bass, three plain ones above).
const IMPEDANCE: Curve = &[(36.0, 7.44), (60.0, 6.18), (96.0, 5.91)];

/// How much harder the hammer meets one outer string than the other.
const IMBALANCE: Curve = &[(60.0, 0.1), (84.0, 0.35)];

/// How much of a pass the top of the band loses, per Hz², in dB a second.
const TOP_LOSS: f32 = 5.0e-7;

/// The hammer's speed at full velocity, in m/s.
pub(super) const FASTEST: f32 = 5.0;

/// The felt's stiffness reaches this many decades either side of its
/// voicing at the ends of `hardness`.
const HARDNESS_DECADES: f32 = 2.0;

/// The hammer's mass is this many times lighter, or heavier, at the ends
/// of `weight`.
const WEIGHT_SPAN: f32 = 3.0;

/// How far past a piano's the stiffness reaches at `stiffness` 1: a bar.
const BAR: f32 = 99.0;

/// How many times faster, or slower, the strings lose energy at the ends of
/// `decay`.
const DECAY_SPAN: f32 = 5.0;

/// How many times more, or less, the top of the band loses at the ends of
/// `brightness`.
const BRIGHTNESS_SPAN: f32 = 10.0;

/// How fast the felt resting on the strings at `mute` 1 takes them down,
/// in dB a second, and how much duller it makes them.
const MUTE_LOSS: f32 = 400.0;
const MUTE_DULLING: f32 = 9.0;

/// How far a damper takes the strings down over `release` seconds, in dB.
const RELEASE_DB: f32 = 60.0;

/// The value of `curve` at `key`.
fn at(curve: Curve, key: f32) -> f32 {
    let (first, last) = (curve[0], curve[curve.len() - 1]);
    if key <= first.0 {
        return first.1;
    }
    if key >= last.0 {
        return last.1;
    }
    let i = curve.iter().position(|point| point.0 > key).unwrap_or(1);
    let (low, high) = (curve[i - 1], curve[i]);
    low.1 + (high.1 - low.1) * (key - low.0) / (high.0 - low.0)
}

/// The MIDI key, fractional, of `hz`.
pub(super) fn key_of(hz: f32) -> f32 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// What a key's hammer is at `hardness` and `weight` (0 to 1, the key's
/// own voicing at 0.5).
pub(super) struct Hammer {
    pub mass: f64,
    pub stiffness: f64,
    pub exponent: f64,
    pub impedance: f64,
    pub imbalance: f32,
}

pub(super) fn hammer(key: f32, hardness: f32, weight: f32) -> Hammer {
    let felt = at(FELT, key) + HARDNESS_DECADES * (2.0 * hardness - 1.0);
    let mass = at(MASS, key) * 1.0e-3 * WEIGHT_SPAN.powf(2.0 * weight - 1.0);
    Hammer {
        mass: mass as f64,
        stiffness: 10f64.powf(felt as f64),
        exponent: at(EXPONENT, key) as f64,
        impedance: at(IMPEDANCE, key) as f64,
        imbalance: at(IMBALANCE, key),
    }
}

/// A piano string's stiffness coefficient `B` at `key`: plain steel
/// strings triple it each octave up; the wound bass turns it up again.
fn piano_stiffness(key: f32) -> f32 {
    3.3e-4 * 3f32.powf((key - 60.0) / 12.0) + 3.5e-5 * 2f32.powf((30.0 - key) / 4.5)
}

/// The stiffness coefficient at `key` and `stiffness` (0 an ideal string,
/// 0.5 a piano's, 1 a bar's).
pub(super) fn stiffness(key: f32, stiffness: f32) -> f32 {
    let s = stiffness.clamp(0.0, 1.0);
    piano_stiffness(key) * ((BAR + 1.0).powf(2.0 * s) - 1.0) / BAR
}

/// How fast a key's strings lose energy, in dB a second: `own` by
/// themselves and `shared` more when they move together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rates {
    pub own: f32,
    pub shared: f32,
}

/// The rates at `key` and `decay` (0 to 1; the key's own at 0.5).
pub(super) fn rates(key: f32, decay: f32) -> Rates {
    let own = log_at(OWN_LOSS, key);
    let together = log_at(TOGETHER_LOSS, key).max(own * 1.05);
    let scale = DECAY_SPAN.powf(1.0 - 2.0 * decay.clamp(0.0, 1.0));
    Rates {
        own: own * scale,
        shared: (together - own) * scale,
    }
}

/// `curve` read through its logarithm: rates spread over decades.
fn log_at(curve: Curve, key: f32) -> f32 {
    let (first, last) = (curve[0], curve[curve.len() - 1]);
    let k = key.clamp(first.0, last.0);
    let i = curve
        .iter()
        .position(|point| point.0 >= k)
        .unwrap_or(0)
        .max(1);
    let (low, high) = (curve[i - 1], curve[i]);
    let t = (k - low.0) / (high.0 - low.0);
    low.1 * (high.1 / low.1).powf(t)
}

/// How much of the top of the band survives a pass round a string at
/// `pitch` (radians per sample) at `brightness` and `mute` (0 to 1), for
/// the strings' three-tap loss filter: 1 keeps it all, 0 none at half the
/// sample rate.
pub(super) fn bright(pitch: f32, sample_rate: f32, brightness: f32, mute: f32) -> f32 {
    let hz = pitch * sample_rate / TAU;
    let scale = BRIGHTNESS_SPAN.powf(1.0 - 2.0 * brightness.clamp(0.0, 1.0))
        * (1.0 + MUTE_DULLING * mute.clamp(0.0, 1.0));
    // The filter loses (1 - b)·(1 - cos ω)/2 of a partial at ω a pass,
    // about 8.69·(1 - b)·ω²/4 dB: equal to the loss asked at every ω.
    let per_pass = TOP_LOSS * scale * sample_rate * sample_rate / (8.686 * TAU * TAU / 4.0 * hz);
    (1.0 - per_pass).clamp(0.0, 1.0)
}

/// The extra loss, in dB a second, of felt resting on the strings at
/// `mute` (0 to 1).
pub(super) fn mute_loss(mute: f32) -> f32 {
    MUTE_LOSS * mute.clamp(0.0, 1.0)
}

/// The extra loss, in dB a second, of a damper that takes the strings
/// down 60 dB in `release` seconds, none at all at the range's `top`.
pub(super) fn damper_loss(release: f32, top: f32) -> f32 {
    if release >= top {
        return 0.0;
    }
    RELEASE_DB * (1.0 / release.max(1.0e-3) - 1.0 / top)
}

/// What one pass round a string at `pitch` (radians per sample) keeps,
/// losing `db` dB a second.
pub(super) fn per_pass(db: f32, pitch: f32, sample_rate: f32) -> f32 {
    let hz = (pitch * sample_rate / TAU).max(1.0);
    crate::dsp::exp2(-db / (6.020_6 * hz))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_found_from_its_pitch() {
        assert!((key_of(440.0) - 69.0).abs() < 1.0e-4);
        assert!((key_of(261.626) - 60.0).abs() < 1.0e-3);
    }

    #[test]
    fn decay_spans_the_strings_losses_either_way() {
        let middle = rates(60.0, 0.5);
        assert!(middle.own > 0.0 && middle.shared > 0.0);
        let long = rates(60.0, 1.0);
        let short = rates(60.0, 0.0);
        assert!((middle.own / long.own - DECAY_SPAN).abs() < 1.0e-3);
        assert!((short.own / middle.own - DECAY_SPAN).abs() < 1.0e-3);
        // Lower strings ring longer.
        assert!(rates(36.0, 0.5).own < middle.own);
        assert!(rates(84.0, 0.5).own > middle.own);
    }

    #[test]
    fn the_top_of_release_lifts_the_damper_away() {
        assert_eq!(damper_loss(10.0, 10.0), 0.0);
        assert!(damper_loss(0.25, 10.0) > damper_loss(2.0, 10.0));
        // 60 dB in a quarter second, less what the top would take.
        assert!((damper_loss(0.25, 10.0) - 234.0).abs() < 1.0e-3);
    }

    #[test]
    fn a_pass_keeps_what_its_loss_leaves() {
        let rate = 48_000.0;
        let pitch = TAU * 100.0 / rate;
        // 6.02 dB a second over 100 passes: half the amplitude.
        let kept = per_pass(6.0206, pitch, rate).powi(100);
        assert!((kept - 0.5).abs() < 1.0e-3);
        assert_eq!(per_pass(0.0, pitch, rate), 1.0);
    }

    #[test]
    fn brightness_and_mute_dull_the_top_of_the_band() {
        let (rate, pitch) = (48_000.0, TAU * 261.63 / 48_000.0);
        let dull = bright(pitch, rate, 0.0, 0.0);
        let bright_ = bright(pitch, rate, 1.0, 0.0);
        assert!(dull < bright_ && bright_ <= 1.0 && dull >= 0.0);
        assert!(bright(pitch, rate, 0.5, 1.0) < bright(pitch, rate, 0.5, 0.0));
    }

    #[test]
    fn stiffness_runs_from_an_ideal_string_to_a_bar() {
        assert_eq!(stiffness(60.0, 0.0), 0.0);
        let piano = stiffness(60.0, 0.5);
        assert!((piano - piano_stiffness(60.0)).abs() < 1.0e-9);
        // A bar's is a hundred and one times a piano's.
        assert!((stiffness(60.0, 1.0) / piano - 101.0).abs() < 1.0e-2);
    }

    #[test]
    fn harder_and_heavier_hammers_follow_their_settings() {
        let soft = hammer(60.0, 0.0, 0.5);
        let hard = hammer(60.0, 1.0, 0.5);
        assert!((hard.stiffness / soft.stiffness - 1.0e4).abs() < 1.0);
        let light = hammer(60.0, 0.5, 0.0);
        let heavy = hammer(60.0, 0.5, 1.0);
        assert!((heavy.mass / light.mass - 9.0).abs() < 1.0e-6);
    }
}
