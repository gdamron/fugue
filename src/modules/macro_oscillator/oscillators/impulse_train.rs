//! Ported from Mutable Instruments' `plaits/dsp/oscillator/oscillator.h`
//! (the impulse train shape; MIT, Copyright 2016 Emilie Gillet), adapted
//! to Fugue's block processing. See THIRD_PARTY_NOTICES.md.

use crate::dsp::Phase;
use crate::modules::macro_oscillator::engine::{
    next_blep_sample, this_blep_sample, EngineBlock, MAX_FREQUENCY,
};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

/// The lowest frequency, in cycles per sample.
const MIN_FREQUENCY: f32 = 0.000_001;

/// A band-limited impulse train: a band-limited saw, differentiated and
/// gently low-passed. The glottal pulse a voice starts from.
pub(in crate::modules::macro_oscillator) struct ImpulseTrainOscillator {
    /// Where the saw is in its cycle, kept exact however long it runs.
    phase: Phase,
    next_sample: f32,
    lowpass: f32,
    previous: f32,
    frequency: FrequencyRamp,
}

impl ImpulseTrainOscillator {
    pub fn new() -> Self {
        Self {
            phase: Phase::from_cycles(0.5),
            next_sample: 0.0,
            lowpass: 1.0,
            previous: 0.0,
            frequency: FrequencyRamp::new(0.001),
        }
    }

    /// Writes a block at `frequency` (cycles per sample) into `out`.
    pub fn render(&mut self, frequency: f64, out: &mut EngineBlock) {
        let frequency = frequency.clamp(f64::from(MIN_FREQUENCY), f64::from(MAX_FREQUENCY));
        let steps = self.frequency.steps(frequency, out.len());
        let mut next_sample = self.next_sample;
        for (sample, f) in out.iter_mut().zip(steps) {
            let mut this_sample = next_sample;
            next_sample = 0.0;
            if self.phase.advance_past_end(f.step) {
                let t = (self.phase.cycles() / f.cycles) as f32;
                this_sample -= this_blep_sample(t);
                next_sample -= next_blep_sample(t);
            }
            next_sample += self.phase.to_f32();
            self.lowpass += 0.25 * ((self.previous - this_sample) - self.lowpass);
            *sample = 4.0 * self.lowpass;
            self.previous = this_sample;
        }
        self.next_sample = next_sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    #[test]
    fn one_pulse_per_cycle_and_no_offset() {
        let mut osc = ImpulseTrainOscillator::new();
        let mut x = vec![0.0; 48_000];
        for block in x.as_chunks_mut().0 {
            osc.render(100.0 / 48_000.0, block);
        }
        let x = &x[4_800..];
        let peak = x.iter().fold(0.0f32, |m, v| m.max(*v));
        let pulses = x
            .windows(2)
            .filter(|w| w[0] < 0.5 * peak && w[1] >= 0.5 * peak)
            .count();
        assert!((pulses as i32 - 90).abs() <= 1, "{pulses}");
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        assert!(mean.abs() < 1e-3, "{mean}");
    }

    #[test]
    fn a_held_note_keeps_exact_time() {
        let cycles = note_57();
        let mut osc = ImpulseTrainOscillator::new();
        osc.render(cycles, &mut [0.0; 12]);
        let start = osc.phase.cycles();
        run(TEN_SECONDS, |out| osc.render(cycles, out));
        assert_on_time("pulses", osc.phase, start, cycles, TEN_SECONDS);
    }
}
