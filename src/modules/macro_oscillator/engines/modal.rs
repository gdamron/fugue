//! Ported from Mutable Instruments' `plaits/dsp/engine/modal_engine.cc` and
//! `plaits/dsp/physical_modelling/modal_voice.cc` (MIT, Copyright 2016
//! Emilie Gillet), adapted to Fugue: the body is the resonator's bank of
//! modes (ported from the same family), struck with Plaits' exciter. See
//! THIRD_PARTY_NOTICES.md.
//!
//! A struck body: a bank of tuned modes rung by a mallet. `harmonics` sets
//! the structure, from crowded partials through harmonic ones to bells and
//! metal plates; `timbre` is the mallet's brightness, `morph` how long the
//! body rings. Un-triggered, it is rubbed by a stream of dust. `aux` is the
//! mallet alone.

use super::dust::dust;
use crate::dsp::physical::{ModalSettings, ModalVoice};
use crate::dsp::{exp2, Rng, Svf};
use crate::modules::macro_oscillator::engine::{EngineBlock, EngineParameters, ENGINE_BLOCK};

/// How many modes the body rings, as in the reference.
const MODES: usize = 24;
/// Where the body is heard from, as a fraction of its length.
const PICKUP: f32 = 0.015;
/// How far `harmonics` glides toward its target per block, at 48 kHz.
const STRUCTURE_SMOOTHING: f32 = 0.01;

pub(in crate::modules::macro_oscillator) struct ModalEngine {
    sample_rate: f32,
    body: ModalVoice,
    mallet: Svf,
    structure: Option<f32>,
    rng: Rng,
    excitation: [f32; ENGINE_BLOCK],
    even: [f32; ENGINE_BLOCK],
}

impl ModalEngine {
    pub fn new(sample_rate: u32) -> Self {
        let mut body = ModalVoice::new(sample_rate);
        body.set_resolution(MODES);
        Self {
            sample_rate: sample_rate.max(1) as f32,
            body,
            mallet: Svf::new(sample_rate, 1_000.0, 1.5),
            structure: None,
            rng: Rng::new(0x30da1),
            excitation: [0.0; ENGINE_BLOCK],
            even: [0.0; ENGINE_BLOCK],
        }
    }

    #[inline(never)]
    pub fn render(&mut self, p: &EngineParameters, out: &mut EngineBlock, aux: &mut EngineBlock) {
        let f0 = p.note_to_frequency(p.note).min(0.49);
        let smoothing = (STRUCTURE_SMOOTHING * 48_000.0 * p.sample_period).min(1.0);
        let structure = self.structure.get_or_insert(p.harmonics);
        *structure += (p.harmonics - *structure) * smoothing;

        let density = p.timbre * p.timbre;
        let brightness = p.timbre + 0.25 * p.accent * (1.0 - p.timbre);
        let damping = p.morph + 0.25 * p.accent * (1.0 - p.morph);
        let sustain = p.untriggered;
        let (range, f, q) = if sustain {
            (36.0, 4.0 * f0, 0.7)
        } else {
            (60.0, 2.0 * f0, 1.5)
        };
        let cutoff = (f * exp2((brightness * (2.0 - brightness) - 0.5) * range / 12.0)).min(0.499);
        self.mallet.set(cutoff * self.sample_rate, q);

        let excitation = &mut self.excitation;
        if sustain {
            let dust_f = 0.000_05 + 0.999_95 * density * density;
            for x in excitation.iter_mut() {
                *x = dust(&mut self.rng, dust_f) * (4.0 - dust_f * 3.0) * p.accent;
            }
        } else {
            excitation.fill(0.0);
            if p.trigger {
                let attenuation = 1.0 - damping * 0.5;
                let amplitude = (0.12 + 0.08 * p.accent) * attenuation;
                excitation[0] = amplitude * exp2(cutoff * cutoff * 2.0) / cutoff;
            }
        }
        for (x, a) in excitation.iter_mut().zip(aux.iter_mut()) {
            *x = self.mallet.process(*x).lowpass;
            *a = *x;
        }

        out.fill(0.0);
        let even = &mut self.even;
        even.fill(0.0);
        let settings = ModalSettings {
            frequency: f0,
            structure: *structure,
            brightness,
            damping,
            position: PICKUP,
        };
        self.body.process(&settings, excitation, out, even);
        for (o, e) in out.iter_mut().zip(even.iter()) {
            *o += e;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::engines::testing::{params, strike, RATE};
    use crate::test_support::signal::{power_db, rms};
    use crate::test_support::tone::cents_from;

    /// `audio` and `aux` of one strike.
    fn struck(p: EngineParameters, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut engine = ModalEngine::new(RATE);
        strike(|p, out, aux| engine.render(p, out, aux), p, seconds)
    }

    fn frame(seconds: f32) -> usize {
        (seconds * RATE as f32) as usize
    }

    /// How bright `x` is: it rises with the frequencies `x` is made of.
    fn brightness(x: &[f32]) -> f32 {
        let changes: Vec<f32> = x.windows(2).map(|w| w[1] - w[0]).collect();
        rms(&changes) / rms(x)
    }

    /// `harmonics` crowds the partials, tunes them or spreads them, around
    /// a fundamental that stays at the note played.
    #[test]
    fn it_sounds_at_its_pitch_while_harmonics_moves_the_partials() {
        for note in [36.0f32, 60.0, 84.0] {
            let hz = 440.0 * ((note - 69.0) / 12.0).exp2();
            // How far the second partial lies from an octave up, in cents.
            let second = [0.0, 0.27, 0.5, 0.7].map(|harmonics| {
                let p = EngineParameters {
                    harmonics,
                    harmonics_target: harmonics,
                    ..params(note, false, false)
                };
                let ring = &struck(p, 0.6).0[frame(0.05)..];
                let cents = cents_from(ring, RATE, hz, -100.0, 100.0);
                assert!(cents.abs() < 3.0, "note {note} at {harmonics}: {cents}");
                cents_from(ring, RATE, 2.0 * hz, -200.0, 400.0)
            });
            let [crowded, tuned, spread, wide] = second;
            assert!(tuned.abs() < 3.0, "note {note}: {second:?}");
            assert!(crowded < -50.0, "note {note}: {second:?}");
            assert!(spread > 50.0 && wide > spread + 200.0, "{second:?}");
        }
    }

    #[test]
    fn morph_rings_the_body_longer() {
        // How far it has fallen a second after the strike, in decibels.
        let falls = [0.1, 0.5, 0.9].map(|morph| {
            let p = EngineParameters {
                morph,
                ..params(48.0, false, false)
            };
            let (x, _) = struck(p, 1.2);
            power_db(&x[..frame(0.1)]) - power_db(&x[frame(1.0)..frame(1.1)])
        });
        assert!(falls.windows(2).all(|w| w[1] < w[0] - 6.0), "{falls:?}");
    }

    /// `timbre` brightens both the mallet and the body, whose upper
    /// partials then last nearly as long as its lower ones.
    #[test]
    fn timbre_brightens_the_mallet_and_the_ring() {
        let heard = [0.1, 0.5, 0.9].map(|timbre| {
            let p = EngineParameters {
                timbre,
                ..params(48.0, false, false)
            };
            let (x, mallet) = struck(p, 0.4);
            let ring = brightness(&x[frame(0.2)..frame(0.3)]);
            let strike = brightness(&x[..frame(0.05)]);
            // How much of the strike's brightness the ring keeps.
            [brightness(&mallet[..frame(0.05)]), strike, ring / strike]
        });
        for (duller, brighter) in [(heard[0], heard[1]), (heard[1], heard[2])] {
            assert!(brighter[0] > 1.5 * duller[0], "mallet: {heard:?}");
            assert!(brighter[1] > 1.3 * duller[1], "strike: {heard:?}");
            assert!(brighter[2] > 1.05 * duller[2], "ring: {heard:?}");
        }
    }
}
