//! Ported from Mutable Instruments' `plaits/dsp/noise/clocked_noise.h`
//! (MIT, Copyright 2016 Emilie Gillet). See THIRD_PARTY_NOTICES.md.

use super::super::filters::Rate;
use crate::dsp::{Phase, Rng};
use crate::modules::macro_oscillator::engine::{next_blep_sample, this_blep_sample, EngineBlock};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

/// Random values held for a clock period, each step band-limited, fading
/// to plain white noise as the clock nears the sample rate.
pub(super) struct ClockedNoise {
    rate: Rate,
    noise_gain: f32,
    rng: Rng,
    /// Where the clock is in its period, kept exact however long it runs.
    phase: Phase,
    /// Whether a sync has asked for a new value at the next sample, as if
    /// the period had just ended.
    synced: bool,
    sample: f32,
    next_sample: f32,
    frequency: FrequencyRamp,
}

impl ClockedNoise {
    pub fn new(sample_rate: u32, seed: u64) -> Self {
        let rate = Rate::new(sample_rate);
        Self {
            rate,
            noise_gain: rate.noise_gain(),
            rng: Rng::new(seed),
            phase: Phase::ZERO,
            synced: false,
            sample: 0.0,
            next_sample: 0.0,
            frequency: FrequencyRamp::new(0.001),
        }
    }

    /// Renders `out` at clock `frequency`, in cycles per sample; `sync`
    /// starts a new value at once.
    pub fn render(&mut self, sync: bool, frequency: f64, out: &mut EngineBlock) {
        let frequencies = self.frequency.steps(frequency.clamp(0.0, 1.0), out.len());
        if sync {
            // The period ends with the next step, from the top.
            self.phase = Phase::ZERO;
            self.synced = true;
        }
        let mut next_sample = self.next_sample;
        for (o, f) in out.iter_mut().zip(frequencies) {
            let mut this_sample = next_sample;
            next_sample = 0.0;
            let raw = self.rng.bipolar();
            // Above a quarter of 48 kHz the held values give way to white
            // noise, whose level per hertz falls as the rate rises.
            let raw_amount = (4.0 * (self.rate.at_48k(f.f32()) - 0.25)).clamp(0.0, 1.0);
            // A clock at the full rate steps a whole cycle, which leaves the
            // phase where it is: it ends a period every sample.
            let wrapped = self.phase.advance_past_end(f.step) || f.cycles >= 1.0;
            let synced = std::mem::take(&mut self.synced);
            if wrapped || synced {
                let t = (self.phase.cycles() / f.cycles) as f32;
                let discontinuity = raw - self.sample;
                this_sample += discontinuity * this_blep_sample(t);
                next_sample += discontinuity * next_blep_sample(t);
                self.sample = raw;
            }
            next_sample += self.sample;
            *o = this_sample + raw_amount * (raw * self.noise_gain - this_sample);
        }
        self.next_sample = next_sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    #[test]
    fn a_slow_clock_holds_its_values() {
        let mut noise = ClockedNoise::new(48_000, 1);
        let mut out = [0.0; 4_800];
        noise.render(false, 100.0 / 48_000.0, &mut [0.0; 12]);
        for block in out.as_chunks_mut().0 {
            noise.render(false, 100.0 / 48_000.0, block);
        }
        // About 100 new values a second: most samples repeat the last.
        let held = out.windows(2).filter(|w| w[0] == w[1]).count();
        assert!(held > 4_600, "{held}");
        assert!(out.iter().all(|s| s.abs() <= 1.5));
    }

    #[test]
    fn sync_starts_a_new_value_at_once() {
        let mut noise = ClockedNoise::new(48_000, 2);
        let mut out = [0.0; 12];
        for _ in 0..100 {
            noise.render(false, 1.0 / 48_000.0, &mut out);
        }
        let before = out[11];
        noise.render(true, 1.0 / 48_000.0, &mut out);
        assert_ne!(out[2], before);
    }

    #[test]
    fn a_held_clock_keeps_exact_time() {
        let cycles = note_57();
        let mut noise = ClockedNoise::new(48_000, 3);
        noise.render(false, cycles, &mut [0.0; 12]);
        let start = noise.phase.cycles();
        run(TEN_SECONDS, |out| noise.render(false, cycles, out));
        assert_on_time("clock", noise.phase, start, cycles, TEN_SECONDS);
    }

    /// A clock at the full rate takes a new value every sample.
    #[test]
    fn a_full_rate_clock_takes_every_value() {
        let mut noise = ClockedNoise::new(48_000, 4);
        noise.render(false, 1.0, &mut [0.0; 12]);
        let mut out = [0.0; 12];
        noise.render(false, 1.0, &mut out);
        assert!(out.windows(2).all(|w| w[0] != w[1]), "{out:?}");
    }
}
