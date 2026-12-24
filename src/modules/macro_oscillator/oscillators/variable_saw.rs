//! Ported from Mutable Instruments' `plaits/dsp/oscillator/variable_saw_oscillator.h`
//! (MIT, Copyright 2016 Emilie Gillet), adapted to Fugue's block processing.
//! See THIRD_PARTY_NOTICES.md.
//!
//! A saw with a notch cut into it at the pulse width, morphing into a
//! triangle: a thinner, more hollow saw than the plain one.

use crate::dsp::{BlockRamp, Phase};
use crate::modules::macro_oscillator::engine::{
    next_blep_sample, next_integrated_blep_sample, this_blep_sample, this_integrated_blep_sample,
    EngineBlock, MAX_FREQUENCY,
};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

const NOTCH_DEPTH: f32 = 0.2;

pub(in crate::modules::macro_oscillator) struct VariableSawOscillator {
    /// Where the saw is in its cycle, kept exact however long it runs.
    phase: Phase,
    /// Whether the phase has passed the end of a cycle the waveform has
    /// not wrapped yet: when the notch's edge comes in the same sample,
    /// the wrap waits a sample.
    lap: bool,
    next_sample: f32,
    previous_pw: f32,
    high: bool,

    frequency: FrequencyRamp,
    pw: BlockRamp,
    waveshape: BlockRamp,
}

impl VariableSawOscillator {
    pub fn new() -> Self {
        Self {
            phase: Phase::ZERO,
            lap: false,
            next_sample: 0.0,
            previous_pw: 0.5,
            high: false,
            frequency: FrequencyRamp::new(0.01),
            pw: BlockRamp::new(0.5),
            waveshape: BlockRamp::new(0.0),
        }
    }

    /// Renders `out.len()` samples at `frequency` (cycles per sample).
    /// `waveshape` runs from the notched saw (0) to a triangle (1). Runs
    /// once a block; inlined, so it is compiled beside its one caller.
    #[inline]
    pub fn render(&mut self, frequency: f64, pw: f32, waveshape: f32, out: &mut EngineBlock) {
        let size = out.len();
        let cycles = frequency.min(f64::from(MAX_FREQUENCY));
        let frequency = cycles as f32;
        let pw = if frequency >= 0.25 {
            0.5
        } else {
            pw.clamp(frequency * 2.0, 1.0 - 2.0 * frequency)
        };

        let fm = self.frequency.steps(cycles, size);
        let mut pwm = self.pw.steps(pw, size);
        let mut waveshape_modulation = self.waveshape.steps(waveshape, size);

        let mut next_sample = self.next_sample;
        for (sample, f) in out.iter_mut().zip(fm) {
            let mut this_sample = next_sample;
            next_sample = 0.0;

            let frequency = f.f32();
            let pw = pwm.next().unwrap_or(pw);
            let waveshape = waveshape_modulation.next().unwrap_or(waveshape);
            let triangle_amount = waveshape;
            let notch_amount = 1.0 - waveshape;
            let slope_up = 1.0 / pw;
            let slope_down = 1.0 / (1.0 - pw);

            self.lap |= self.phase.advance_past_end(f.step);

            if !self.high && self.reading() >= pw {
                let triangle_step = (slope_up + slope_down) * frequency * triangle_amount;
                let notch = (NOTCH_DEPTH + 1.0 - pw) * notch_amount;
                let t = (self.reading() - pw) / (self.previous_pw - pw + frequency);
                this_sample += notch * this_blep_sample(t);
                next_sample += notch * next_blep_sample(t);
                this_sample -= triangle_step * this_integrated_blep_sample(t);
                next_sample -= triangle_step * next_integrated_blep_sample(t);
                self.high = true;
            } else if self.lap {
                self.lap = false;
                let triangle_step = (slope_up + slope_down) * frequency * triangle_amount;
                let notch = (NOTCH_DEPTH + 1.0) * notch_amount;
                let t = (self.phase.cycles() / f.cycles) as f32;
                this_sample -= notch * this_blep_sample(t);
                next_sample -= notch * next_blep_sample(t);
                this_sample += triangle_step * this_integrated_blep_sample(t);
                next_sample += triangle_step * next_integrated_blep_sample(t);
                self.high = false;
            }

            let phase = self.reading();
            let notch_saw = if phase < pw { phase } else { 1.0 + NOTCH_DEPTH };
            let triangle = if phase < pw {
                phase * slope_up
            } else {
                1.0 - (phase - pw) * slope_down
            };
            next_sample += notch_saw * notch_amount + triangle * triangle_amount;
            self.previous_pw = pw;

            *sample = (2.0 * this_sample - 1.0) / (1.0 + NOTCH_DEPTH);
        }
        self.next_sample = next_sample;
    }

    /// The phase as the waveform reads it: past 1 while a wrap waits.
    #[inline]
    fn reading(&self) -> f32 {
        self.phase.to_f32() + if self.lap { 1.0 } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    #[test]
    fn a_held_note_keeps_exact_time() {
        let mut osc = VariableSawOscillator::new();
        let cycles = note_57();
        // The first block glides up from rest; time is kept from there.
        osc.render(cycles, 0.5, 0.5, &mut [0.0; 12]);
        let start = osc.phase.cycles();
        run(TEN_SECONDS, |out| osc.render(cycles, 0.5, 0.5, out));
        assert!(!osc.lap);
        assert_on_time("saw", osc.phase, start, cycles, TEN_SECONDS);
    }
}
