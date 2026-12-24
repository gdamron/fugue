//! Ported from Mutable Instruments' `plaits/dsp/drums/hi_hat.h`
//! (`SquareNoise`, `RingModNoise`) and the square and saw shapes of
//! `plaits/dsp/oscillator/oscillator.h` (MIT, Copyright 2016 Emilie
//! Gillet). See THIRD_PARTY_NOTICES.md.
//!
//! The clangorous sources under a hi-hat: detuned square waves summed, or
//! square waves ring-modulated by saws, so no pitch stands out.

use super::super::filters::Rate;
use crate::dsp::{Phase, PhaseStep};
use crate::modules::macro_oscillator::engine::{
    next_blep_sample, this_blep_sample, EngineBlock, MAX_FREQUENCY,
};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

/// Six square waves at inharmonic ratios of the pitch, summed: the six
/// Schmitt-trigger oscillators of a classic analog hi-hat circuit.
#[derive(Default)]
pub(super) struct SquareNoise {
    phases: [Phase; 6],
}

impl SquareNoise {
    /// The oscillators' ratios to the pitch (nominally 414 Hz).
    const RATIOS: [f32; 6] = [1.0, 1.304, 1.466, 1.787, 1.932, 2.536];

    /// Renders `out` at pitch `f0`, in cycles per sample.
    pub fn render(&mut self, f0: f64, out: &mut EngineBlock) {
        let increments =
            Self::RATIOS.map(|r| PhaseStep::from_cycles((f0 * f64::from(r)).min(0.499)));
        for o in out.iter_mut() {
            let mut high = 0u32;
            for (phase, increment) in self.phases.iter_mut().zip(increments) {
                phase.advance(increment);
                high += u32::from(phase.to_f32() >= 0.5);
            }
            *o = 0.33 * high as f32 - 1.0;
        }
    }
}

/// Which band-limited wave a [`BlepOscillator`] draws.
#[derive(Clone, Copy)]
enum Shape {
    Square,
    Saw,
}

/// A square or saw wave at a fixed pulse width of a half, its steps
/// smoothed with a polyBLEP.
struct BlepOscillator {
    shape: Shape,
    /// Where the wave is in its cycle, kept exact however long it runs.
    phase: Phase,
    next_sample: f32,
    high: bool,
    frequency: FrequencyRamp,
}

impl BlepOscillator {
    fn new(shape: Shape) -> Self {
        Self {
            shape,
            phase: Phase::from_cycles(0.5),
            next_sample: 0.0,
            high: true,
            frequency: FrequencyRamp::new(0.001),
        }
    }

    fn render(&mut self, frequency: f64, out: &mut EngineBlock) {
        const PW: f32 = 0.5;
        let frequency = frequency.clamp(0.000_001, f64::from(MAX_FREQUENCY));
        let frequencies = self.frequency.steps(frequency, out.len());
        let mut next_sample = self.next_sample;
        for (o, f) in out.iter_mut().zip(frequencies) {
            let mut this_sample = next_sample;
            next_sample = 0.0;
            let wrapped = self.phase.advance_past_end(f.step);
            // How far into the sample the cycle ended, when it did.
            let wrap_time = || (self.phase.cycles() / f.cycles) as f32;
            match self.shape {
                Shape::Saw => {
                    if wrapped {
                        let t = wrap_time();
                        this_sample -= this_blep_sample(t);
                        next_sample -= next_blep_sample(t);
                    }
                    next_sample += self.phase.to_f32();
                }
                Shape::Square => {
                    // The phase as the edge reads it: past 1 until the
                    // wrap below takes it.
                    let phase = self.phase.to_f32() + if wrapped { 1.0 } else { 0.0 };
                    if self.high ^ (phase >= PW) {
                        let t = (phase - PW) / f.f32();
                        this_sample += this_blep_sample(t);
                        next_sample += next_blep_sample(t);
                        self.high = phase >= PW;
                    }
                    if wrapped {
                        let t = wrap_time();
                        this_sample -= this_blep_sample(t);
                        next_sample -= next_blep_sample(t);
                        self.high = false;
                    }
                    next_sample += if self.phase.to_f32() < PW { 0.0 } else { 1.0 };
                }
            }
            *o = 2.0 * this_sample - 1.0;
        }
        self.next_sample = next_sample;
    }
}

/// Three square waves, each ring-modulated by a saw far above it.
pub(super) struct RingModNoise {
    rate: Rate,
    sample_rate: f64,
    pairs: [(BlepOscillator, BlepOscillator); 3],
}

impl RingModNoise {
    /// The pairs' frequencies, in hertz, at full pitch.
    const PAIRS: [(f32, f32); 3] = [(200.0, 7_530.0), (510.0, 8_075.0), (730.0, 10_500.0)];

    pub fn new(sample_rate: u32) -> Self {
        Self {
            rate: Rate::new(sample_rate),
            sample_rate: f64::from(sample_rate.max(1)),
            pairs: std::array::from_fn(|_| {
                (
                    BlepOscillator::new(Shape::Square),
                    BlepOscillator::new(Shape::Saw),
                )
            }),
        }
    }

    /// Renders `out` at pitch `f0`, in cycles per sample; `square` and
    /// `saw` are scratch of the same length.
    pub fn render(
        &mut self,
        f0: f64,
        square: &mut EngineBlock,
        saw: &mut EngineBlock,
        out: &mut EngineBlock,
    ) {
        // Pitches well under 480 Hz pull the pairs down with them.
        let ratio = f0 / (0.01 / f64::from(self.rate.at_48k(1.0)) + f0);
        out.fill(0.0);
        for ((low, high), (low_hz, high_hz)) in self.pairs.iter_mut().zip(Self::PAIRS) {
            low.render(f64::from(low_hz) / self.sample_rate * ratio, square);
            high.render(f64::from(high_hz) / self.sample_rate * ratio, saw);
            for ((o, a), b) in out.iter_mut().zip(&*square).zip(&*saw) {
                *o += a * b;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    #[test]
    fn the_squares_sum_to_seven_levels_in_range() {
        let mut noise = SquareNoise::default();
        let mut out = [0.0; 4_800];
        for block in out.as_chunks_mut().0 {
            noise.render(414.0 / 48_000.0, block);
        }
        let mut levels: Vec<i32> = out
            .iter()
            .map(|s| ((s + 1.0) / 0.33).round() as i32)
            .collect();
        levels.sort_unstable();
        levels.dedup();
        assert_eq!(levels.len(), 7, "{levels:?}");
        assert!(out.iter().all(|s| (-1.0..=0.99).contains(s)));
    }

    #[test]
    fn a_blep_wave_crosses_at_its_frequency_and_stays_in_range() {
        for shape in [Shape::Square, Shape::Saw] {
            let mut osc = BlepOscillator::new(shape);
            let mut out = [0.0; 48_000];
            // The first block glides up from rest.
            osc.render(100.0 / 48_000.0, &mut [0.0; 12]);
            for block in out.as_chunks_mut().0 {
                osc.render(100.0 / 48_000.0, block);
            }
            let rises = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            assert!((99..=101).contains(&rises), "{rises}");
            assert!(out.iter().all(|s| s.abs() <= 1.01));
        }
    }

    #[test]
    fn the_ring_modulated_noise_is_dense_and_bounded() {
        let mut noise = RingModNoise::new(48_000);
        let (mut a, mut b, mut out) = ([0.0; 12], [0.0; 12], [0.0; 480]);
        for block in out.as_chunks_mut().0 {
            noise.render(2.0 * 414.0 / 48_000.0, &mut a, &mut b, block);
        }
        let rms = (out.iter().map(|s| s * s).sum::<f32>() / 480.0).sqrt();
        assert!(rms > 0.5, "{rms}");
        assert!(out.iter().all(|s| s.abs() <= 3.1));
    }

    #[test]
    fn held_pitches_keep_exact_time() {
        let cycles = note_57();
        for shape in [Shape::Square, Shape::Saw] {
            let mut osc = BlepOscillator::new(shape);
            osc.render(cycles, &mut [0.0; 12]);
            let start = osc.phase.cycles();
            run(TEN_SECONDS, |out| osc.render(cycles, out));
            assert_on_time("blep", osc.phase, start, cycles, TEN_SECONDS);
        }
        let mut noise = SquareNoise::default();
        run(TEN_SECONDS, |out| noise.render(cycles, out));
        for (phase, ratio) in noise.phases.iter().zip(SquareNoise::RATIOS) {
            let rate = cycles * f64::from(ratio);
            assert_on_time("square", *phase, 0.0, rate, TEN_SECONDS);
        }
    }
}
