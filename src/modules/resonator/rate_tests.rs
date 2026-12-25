//! A struck voice keeps its pitch and its ring time at every sample rate.

use super::tests::resonator_at;
use super::*;
use crate::test_support::signal::{peak, power_db};
use crate::test_support::tone::cents_from;

const HOST: usize = 256;
const DAMPING: f32 = 0.25;
/// As long as a voice is listened to. The sympathetic halo rings on for half
/// a minute, so only its pitch and how fast it falls are checked.
const LONGEST: f32 = 3.0;
/// How near, in decibels, each of `MODELS` falls to what it does at 48 kHz.
/// Ringing twice as long would be 20, 2.7 and 25 off.
const NEAR: [f32; MODELS.len()] = [0.5, 2.0, 4.0];

/// What one strike at 220 Hz plays, up to a little past the time it is
/// stated to ring for.
struct Strike {
    rate: u32,
    ring: f32,
    played: Vec<f32>,
}

impl Strike {
    fn at(rate: u32, model: usize) -> Self {
        let ring = ring_seconds(MODELS[model], DAMPING).unwrap();
        let mut r = resonator_at(rate);
        r.set_control("model", model as f32).unwrap();
        r.set_control("damping", DAMPING).unwrap();
        let frames = ((ring.min(LONGEST) + 0.1) * rate as f32) as usize;
        let mut played = Vec::with_capacity(frames + HOST);
        while played.len() < frames {
            let strum = if played.is_empty() { 1.0 } else { 0.0 };
            r.inputs[STRUM_IN][..HOST].fill(strum);
            r.process(HOST);
            played.extend_from_slice(&r.audio[..HOST]);
        }
        Self { rate, ring, played }
    }

    fn between(&self, from: f32, to: f32) -> &[f32] {
        let frame = |seconds: f32| (seconds * self.rate as f32) as usize;
        &self.played[frame(from)..frame(to)]
    }

    fn cents(&self) -> f32 {
        cents_from(self.between(0.02, 0.44), self.rate, 220.0, -60.0, 60.0)
    }

    /// How many decibels it falls over the same third of its ring.
    fn fall(&self) -> f32 {
        let level = |from: f32| power_db(self.between(from, from + 0.02));
        let ring = self.ring.min(LONGEST);
        level(ring / 6.0) - level(ring / 2.0)
    }
}

#[test]
fn a_strike_keeps_its_pitch_and_ring_time_at_other_sample_rates() {
    for (model, name) in MODELS.iter().enumerate() {
        let fall = Strike::at(48_000, model).fall();
        for rate in [44_100, 96_000] {
            let strike = Strike::at(rate, model);
            let cents = strike.cents();
            assert!(cents.abs() < 2.0, "{name} at {rate} Hz: {cents} cents off");
            let off = strike.fall() - fall;
            assert!(
                off.abs() < NEAR[model],
                "{name} at {rate} Hz: falls {off} dB more"
            );
            if strike.ring < LONGEST {
                let left = peak(strike.between(strike.ring, strike.ring + 0.1));
                // -90 dBFS.
                assert!(left < 3.16e-5, "{name} at {rate} Hz: rings on at {left}");
            }
        }
    }
}
