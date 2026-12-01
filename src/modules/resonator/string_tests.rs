//! The string models play in tune and rest at zero.

use super::tests::resonator;
use super::*;
use crate::test_support::tone::{cents_from, offset};

const RATE: u32 = 48_000;
const HOST: usize = 256;
/// C2, C4, C6, C7 and C8.
const OCTAVES: [f32; 5] = [65.41, 261.63, 1046.5, 2093.0, 4186.0];
const PITCHES: [f32; 5] = [41.2, 110.0, 440.0, 1000.0, 2093.0];

/// Plays one host block, strummed or not, and returns the mono sum.
fn block(r: &mut Resonator, strum: bool) -> Vec<f32> {
    r.inputs[STRUM_IN][..HOST].fill(if strum { 1.0 } else { 0.0 });
    r.process(HOST);
    r.audio[..HOST].to_vec()
}

/// A resonator set to `model` at `hz`, with `shape` controls set.
fn voiced(model: &str, hz: f32, shape: &[(&str, f32)]) -> Resonator {
    let mut r = resonator();
    let position = MODELS.iter().position(|name| *name == model).unwrap();
    r.set_control("model", position as f32).unwrap();
    r.set_control("frequency", hz).unwrap();
    for (key, value) in shape {
        r.set_control(key, *value).unwrap();
    }
    r
}

/// Strikes `r` once with the internal exciter and returns `seconds` of it.
fn strike(r: &mut Resonator, seconds: f32) -> Vec<f32> {
    let blocks = (seconds * RATE as f32) as usize / HOST;
    (0..blocks).flat_map(|b| block(r, b == 0)).collect()
}

/// How far `model`'s fundamental lies from `hz`, in cents, over the ring
/// that follows the first tenth of a second.
fn cents_off(model: &str, hz: f32, structure: f32) -> f32 {
    let shape = [("structure", structure), ("damping", 0.7)];
    let x = strike(&mut voiced(model, hz, &shape), 0.8);
    cents_from(&x[RATE as usize / 10..], RATE, hz, -60.0, 300.0)
}

/// `structure` shapes the string's partials and leaves its pitch alone:
/// buzzing below 0.24, plain at 0.25 and stiff above 0.26, the fundamental
/// is the played note. (Past about 0.8 the string's length wobbles on
/// purpose, and its pitch with it.)
#[test]
fn the_string_holds_its_pitch_at_every_structure() {
    for structure in [0.0f32, 0.1, 0.2, 0.25, 0.27, 0.3, 0.4, 0.6, 0.75] {
        for hz in PITCHES {
            let cents = cents_off("string", hz, structure);
            assert!(
                cents.abs() < 3.0,
                "structure {structure} at {hz} Hz: {cents} cents"
            );
        }
    }
}

/// The played string of a sympathetic voice is the note, wherever
/// `structure` tunes the halo above it.
#[test]
fn the_played_sympathetic_string_holds_its_pitch() {
    for structure in [0.25f32, 0.6, 1.0] {
        for hz in PITCHES {
            let cents = cents_off("sympathetic_strings", hz, structure);
            assert!(
                cents.abs() < 3.0,
                "structure {structure} at {hz} Hz: {cents} cents"
            );
        }
    }
}

/// A pluck is a burst of noise shorter than a period, with an average of
/// its own. The string holds none of it: neither as an offset that rings
/// as long as the note, nor as a thump under the strike.
#[test]
fn a_strike_leaves_no_offset() {
    let frames = |seconds: f32| (seconds * RATE as f32) as usize;
    for model in ["string", "sympathetic_strings"] {
        for hz in OCTAVES {
            let x = strike(&mut voiced(model, hz, &[("damping", 0.6)]), 0.6);
            let ring = offset(&x[frames(0.05)..frames(0.55)]);
            assert!(ring.abs() < 0.002, "{model} at {hz} Hz rings at {ring}");
            let thump = offset(&x[frames(0.005)..frames(0.05)]);
            assert!(thump.abs() < 0.01, "{model} at {hz} Hz thumps {thump}");
        }
    }
}
