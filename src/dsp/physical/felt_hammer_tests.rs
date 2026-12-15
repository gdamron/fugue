use std::f32::consts::TAU;

use super::*;
use crate::dsp::physical::unison::{Losses, Strike, Stringing, Unison, MAX_STRINGS};

const RATE: u32 = 48_000;

/// A middle-C hammer's felt, `mass` kilograms.
fn felt(mass: f64) -> Felt {
    Felt {
        mass,
        stiffness: 1.1e9,
        exponent: 2.5,
        give: 0.0,
    }
}

/// The force a hammer thrown at `speed` presses one string at `hz` with,
/// frame by frame, for 30 ms.
fn strike(hz: f32, felt: Felt, speed: f64) -> Vec<f32> {
    let mut strings = Unison::new(RATE, 2400);
    strings.retune(
        &Stringing {
            pitch: TAU * hz / RATE as f32,
            stiffness: 0.0,
            position: 0.12,
            count: 1,
            detune: 0.0,
            back: 2,
        },
        0,
    );
    strings.strike(&Strike {
        felt,
        speed,
        impedance: 2.0,
        imbalance: 0.0,
    });
    let losses = Losses {
        gain: [0.999; MAX_STRINGS],
        bright: 0.9,
        coupling: 0.0,
    };
    (0..RATE as usize * 3 / 100)
        .map(|_| strings.frame(&losses, 1.0, 0).1)
        .collect()
}

/// How long a force stays above 1% of its peak, in milliseconds, between
/// its first and last crossing.
fn contact_ms(force: &[f32]) -> f32 {
    let peak = force.iter().fold(0.0f32, |most, &f| most.max(f));
    let above: Vec<usize> = (0..force.len())
        .filter(|&i| force[i] > 0.01 * peak)
        .collect();
    (above.last().unwrap() - above[0]) as f32 * 1000.0 / RATE as f32
}

#[test]
fn the_felt_only_ever_pushes_and_the_hammer_leaves() {
    let force = strike(261.63, felt(3.0e-3), 2.5);
    assert!(force.iter().all(|&f| f >= 0.0 && f.is_finite()));
    assert!(force.iter().any(|&f| f > 0.0));
    let ms = contact_ms(&force);
    assert!(ms > 0.3 && ms < 6.0, "contact {ms} ms");
}

#[test]
fn a_harder_throw_presses_harder_and_leaves_sooner() {
    let soft = strike(261.63, felt(3.0e-3), 1.0);
    let hard = strike(261.63, felt(3.0e-3), 5.0);
    let peak = |f: &[f32]| f.iter().fold(0.0f32, |most, &x| most.max(x));
    assert!(peak(&hard) > 4.0 * peak(&soft));
    assert!(contact_ms(&hard) < contact_ms(&soft));
}

#[test]
fn a_heavier_hammer_stays_on_the_strings_longer() {
    let light = strike(261.63, felt(1.0e-3), 2.5);
    let heavy = strike(261.63, felt(9.0e-3), 2.5);
    assert!(contact_ms(&heavy) > 1.5 * contact_ms(&light));
}

#[test]
fn a_hammer_that_is_not_thrown_never_touches() {
    let force = strike(261.63, felt(3.0e-3), 0.0);
    assert!(force.iter().all(|&f| f == 0.0));
}
