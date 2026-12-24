//! Ported from Mutable Instruments' `plaits/dsp/oscillator/oscillator.h`
//! (the slope shape; MIT, Copyright 2016 Emilie Gillet), adapted to Fugue's
//! block processing. See THIRD_PARTY_NOTICES.md.

use crate::dsp::{BlockRamp, Phase};
use crate::modules::macro_oscillator::engine::{
    next_integrated_blep_sample, this_integrated_blep_sample, EngineBlock, MAX_FREQUENCY,
};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

/// The lowest frequency, as a fraction of the sample rate.
const MIN_FREQUENCY: f32 = 0.000_001;

/// A band-limited slope: a ramp up for `pw` of the cycle and down for the
/// rest, so a `pw` of 0.5 is a triangle and one near 1 a saw. The corners
/// are smoothed with integrated polyBLEPs.
pub(in crate::modules::macro_oscillator) struct SlopeOscillator {
    /// Where the slope is in its cycle, kept exact however long it runs.
    phase: Phase,
    next_sample: f32,
    /// Whether the phase is on the rising part.
    high: bool,
    frequency: FrequencyRamp,
    pw: BlockRamp,
}

impl SlopeOscillator {
    pub fn new() -> Self {
        Self {
            phase: Phase::from_cycles(0.5),
            next_sample: 0.0,
            high: true,
            frequency: FrequencyRamp::new(0.001),
            pw: BlockRamp::new(0.5),
        }
    }

    /// Renders `out.len()` samples at `frequency` (cycles per sample) with
    /// the rise taking `pw` of the cycle, both glided across the block.
    pub fn render(&mut self, frequency: f64, pw: f32, out: &mut EngineBlock) {
        let cycles = frequency.clamp(f64::from(MIN_FREQUENCY), f64::from(MAX_FREQUENCY));
        let frequency = cycles as f32;
        let pw = pw.clamp(frequency * 2.0, 1.0 - 2.0 * frequency);
        let size = out.len();
        let frequencies = self.frequency.steps(cycles, size);
        let pws = self.pw.steps(pw, size);
        let mut next_sample = self.next_sample;

        for (o, (f, pw)) in out.iter_mut().zip(frequencies.zip(pws)) {
            let mut this_sample = next_sample;
            next_sample = 0.0;
            let frequency = f.f32();
            let wrapped = self.phase.advance_past_end(f.step);
            // The phase as the corners read it: past 1 until the wrap
            // below takes it.
            let phase = self.phase.to_f32() + if wrapped { 1.0 } else { 0.0 };

            let slope_up = 1.0 / pw;
            let slope_down = 1.0 / (1.0 - pw);
            let discontinuity = (slope_up + slope_down) * frequency;
            if self.high ^ (phase < pw) {
                let t = (phase - pw) / frequency;
                this_sample -= this_integrated_blep_sample(t) * discontinuity;
                next_sample -= next_integrated_blep_sample(t) * discontinuity;
                self.high = phase < pw;
            }
            if wrapped {
                let t = (self.phase.cycles() / f.cycles) as f32;
                this_sample += this_integrated_blep_sample(t) * discontinuity;
                next_sample += next_integrated_blep_sample(t) * discontinuity;
                self.high = true;
            }
            let phase = self.phase.to_f32();
            next_sample += if self.high {
                phase * slope_up
            } else {
                1.0 - (phase - pw) * slope_down
            };
            *o = 2.0 * this_sample - 1.0;
        }
        self.next_sample = next_sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    #[test]
    fn a_held_note_keeps_exact_time() {
        let cycles = note_57();
        let mut osc = SlopeOscillator::new();
        osc.render(cycles, 0.5, &mut [0.0; 12]);
        let start = osc.phase.cycles();
        run(TEN_SECONDS, |out| osc.render(cycles, 0.3, out));
        assert_on_time("slope", osc.phase, start, cycles, TEN_SECONDS);
    }
}
