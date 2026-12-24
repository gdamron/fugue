//! Ported from Mutable Instruments' `plaits/dsp/oscillator/harmonic_oscillator.h`
//! (MIT, Copyright 2016 Emilie Gillet), adapted to Fugue's block
//! processing. See THIRD_PARTY_NOTICES.md.

use crate::dsp::{sine, BlockRamp, Phase};
use crate::modules::macro_oscillator::engine::{EngineBlock, ENGINE_BLOCK};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

/// How many harmonics one oscillator renders.
pub(in crate::modules::macro_oscillator) const HARMONIC_BATCH: usize = 12;

/// A bank of [`HARMONIC_BATCH`] consecutive harmonics, starting at
/// `first`, summed with the Chebyshev recurrence: one table read per
/// sample (three above the first batch) instead of one per harmonic.
/// Harmonics fade as they near Nyquist and stop there.
pub(in crate::modules::macro_oscillator) struct HarmonicOscillator {
    first: usize,
    /// The fundamental's phase, kept exact however long it runs.
    phase: Phase,
    frequency: FrequencyRamp,
    amplitudes: [BlockRamp; HARMONIC_BATCH],
}

impl HarmonicOscillator {
    /// A bank whose lowest harmonic is number `first` (1 is the
    /// fundamental).
    pub fn new(first: usize) -> Self {
        Self {
            first: first.max(1),
            phase: Phase::ZERO,
            frequency: FrequencyRamp::new(0.0),
            amplitudes: [BlockRamp::new(0.0); HARMONIC_BATCH],
        }
    }

    /// Renders the harmonics of `frequency` (cycles per sample) at
    /// `amplitudes`, writing into `out` if this is the first batch and
    /// adding to it otherwise.
    #[inline(never)]
    pub fn render(&mut self, frequency: f64, amplitudes: &[f32], out: &mut EngineBlock) {
        let cycles = frequency.min(0.5);
        let frequency = cycles as f32;
        let first = self.first as f32;
        // Each harmonic's levels are worked out for the whole block first,
        // several frames at a time; the sum below cannot be.
        let mut levels = [[0.0; ENGINE_BLOCK]; HARMONIC_BATCH];
        for (i, level) in levels.iter_mut().enumerate() {
            let f = (frequency * (first + i as f32)).min(0.5);
            self.amplitudes[i].fill(amplitudes[i] * (1.0 - f * 2.0), level);
        }
        let frequencies = self.frequency.steps(cycles, ENGINE_BLOCK);

        for (frame, (o, f)) in out.iter_mut().zip(frequencies).enumerate() {
            self.phase.advance(f.step);
            let phase = self.phase.to_f32();
            let two_x = 2.0 * sine(phase);
            // The recurrence runs on Chebyshev polynomials of sin: term n
            // is a harmonic n at full level.
            let (mut previous, mut current) = if self.first == 1 {
                (1.0, two_x * 0.5)
            } else {
                (sine(phase * (first - 1.0) + 0.25), sine(phase * first))
            };
            let mut sum = 0.0;
            for level in &levels {
                sum += level[frame] * current;
                let next = two_x * current - previous;
                previous = current;
                current = next;
            }
            if self.first == 1 {
                *o = sum;
            } else {
                *o += sum;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};
    use crate::test_support::signal::peak;

    /// Rising zero crossings of harmonic `n` alone, over 4800 samples at
    /// 0.01 cycles per sample.
    fn crossings(n: usize) -> usize {
        let first = if n > HARMONIC_BATCH {
            HARMONIC_BATCH + 1
        } else {
            1
        };
        let mut oscillator = HarmonicOscillator::new(first);
        let mut amplitudes = [0.0; HARMONIC_BATCH];
        amplitudes[n - first] = 1.0;
        let mut out = vec![0.0; 4800];
        for block in out.as_chunks_mut().0 {
            block.fill(0.0);
            oscillator.render(0.01, &amplitudes, block);
        }
        let peak = peak(&out[480..]);
        assert!(peak > 0.5 && peak < 1.01, "harmonic {n} peak {peak}");
        out[480..]
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count()
    }

    #[test]
    fn each_harmonic_sounds_at_its_multiple() {
        // 4320 samples at 0.01 cycles is 43.2 cycles of the fundamental.
        for n in [1, 2, 5, 12, 13, 20] {
            let expected = 43.2 * n as f32;
            let got = crossings(n) as f32;
            assert!((got - expected).abs() <= 1.0, "harmonic {n}: {got}");
        }
    }

    #[test]
    fn a_held_note_keeps_exact_time() {
        let cycles = note_57();
        let mut osc = HarmonicOscillator::new(1);
        let amplitudes = [0.5; HARMONIC_BATCH];
        osc.render(cycles, &amplitudes, &mut [0.0; 12]);
        let start = osc.phase.cycles();
        run(TEN_SECONDS, |out| osc.render(cycles, &amplitudes, out));
        assert_on_time("harmonics", osc.phase, start, cycles, TEN_SECONDS);
    }
}
