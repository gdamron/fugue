//! Ported from Mutable Instruments' `plaits/dsp/drums/synthetic_snare_drum.h`
//! (MIT, Copyright 2016 Emilie Gillet). See THIRD_PARTY_NOTICES.md.
//!
//! A model of a classic hybrid snare: two detuned, softly clipped
//! triangles for the shell, swept by a pitch blip, beside band-limited
//! noise that holds a moment before it decays.

use super::super::filters::{tan_fast, ModeFilter, OnePoleFilter, Rate};
use crate::dsp::{flush, BlockGlide, Phase, PhaseStep, Rng};
use crate::modules::macro_oscillator::engine::{semitones_to_ratio, EngineBlock};

/// One block's settings, each 0 to 1 unless noted.
pub(super) struct SyntheticSnareSettings {
    pub sustain: bool,
    pub trigger: bool,
    pub accent: f32,
    /// The pitch, in cycles per sample.
    pub f0: f32,
    /// The same in `f64`, for a sustained drum's phases to keep exact time.
    pub cycles: f64,
    pub fm_amount: f32,
    pub decay: f32,
    pub snappy: f32,
}

pub(super) struct SyntheticSnareDrum {
    rate: Rate,
    rng: Rng,
    noise_gain: f32,
    /// The shell's two oscillators: restarted by each strike, and kept
    /// exact however long a sustained drum runs.
    phases: [Phase; 2],
    /// The whole cycles each oscillator reads above its exact fraction:
    /// the shared reset line holds a wrap back until its threshold, and can
    /// bend a phase below zero (-1 here).
    laps: [i32; 2],
    drum_amplitude: f32,
    snare_amplitude: f32,
    fm: f32,
    hold: usize,
    sustain_gain: BlockGlide,
    drum_level: BlockGlide,
    snare_level: BlockGlide,
    drum_lp: OnePoleFilter,
    snare_hp: OnePoleFilter,
    snare_lp: ModeFilter,
}

/// A triangle, offset and softly clipped toward a sine.
#[inline]
fn distorted_sine(phase: f32) -> f32 {
    let triangle = (if phase < 0.5 { phase } else { 1.0 - phase }) * 4.0 - 1.3;
    2.0 * triangle / (1.0 + triangle.abs())
}

impl SyntheticSnareDrum {
    pub fn new(sample_rate: u32) -> Self {
        let rate = Rate::new(sample_rate);
        Self {
            rate,
            rng: Rng::new(0x5e1f),
            noise_gain: rate.noise_gain(),
            phases: [Phase::ZERO; 2],
            laps: [0; 2],
            drum_amplitude: 0.0,
            snare_amplitude: 0.0,
            fm: 0.0,
            hold: 0,
            sustain_gain: BlockGlide::default(),
            drum_level: BlockGlide::default(),
            snare_level: BlockGlide::default(),
            drum_lp: OnePoleFilter::default(),
            snare_hp: OnePoleFilter::default(),
            snare_lp: ModeFilter::default(),
        }
    }

    #[inline(never)]
    pub fn render(&mut self, s: &SyntheticSnareSettings, out: &mut EngineBlock) {
        let size = out.len();
        let decay = s.decay;
        let decay_xt = decay * (1.0 + decay * (decay - 1.0));
        let fm_amount = s.fm_amount * s.fm_amount;
        let drum_decay = 1.0
            - self.rate.per_second(0.015)
                * semitones_to_ratio(-decay_xt * 72.0 - fm_amount * 12.0 + s.snappy * 7.0);
        let snare_decay =
            1.0 - self.rate.per_second(0.01) * semitones_to_ratio(-decay * 60.0 - s.snappy * 7.0);
        let fm_decay = 1.0 - self.rate.per_second(0.007);

        let snappy = (s.snappy * 1.1 - 0.05).clamp(0.0, 1.0);
        self.drum_level.start((1.0 - snappy).sqrt(), size);
        self.snare_level.start(snappy.sqrt(), size);

        let snare_f_min = (10.0 * s.f0).min(0.5);
        let snare_f_max = (35.0 * s.f0).min(0.5);
        self.snare_hp.set_g(tan_fast(snare_f_min));
        self.snare_lp
            .set_g_q(tan_fast(snare_f_max), 0.5 + 2.0 * snappy);
        self.drum_lp.set_g(tan_fast(3.0 * s.f0));

        if s.trigger {
            self.drum_amplitude = 0.3 + 0.7 * s.accent;
            self.snare_amplitude = self.drum_amplitude;
            self.fm = 1.0;
            self.phases = [Phase::ZERO; 2];
            self.laps = [0; 2];
            self.hold = self.rate.samples(0.04 + decay * 0.03);
        }
        self.sustain_gain.start(s.accent * decay, size);

        let f0_48k = self.rate.at_48k(s.f0);
        let reset_noise_amount = ((0.125 - f0_48k) * 8.0).clamp(0.0, 1.0).powi(2) * fm_amount;

        for (i, o) in out.iter_mut().enumerate() {
            let gain = self.sustain_gain.next();
            if s.sustain {
                self.snare_amplitude = gain;
                self.drum_amplitude = gain;
                self.fm = 0.0;
            } else {
                // The drum's long tail decays on every other sample.
                if self.drum_amplitude > 0.03 || (size - 1 - i).is_multiple_of(2) {
                    self.drum_amplitude = flush(self.drum_amplitude * drum_decay);
                }
                if self.hold > 0 {
                    self.hold -= 1;
                } else {
                    self.snare_amplitude = flush(self.snare_amplitude * snare_decay);
                }
                self.fm = flush(self.fm * fm_decay);
            }

            // The oscillators reset each other a little, as the circuit's
            // shared reset line does.
            let mut reset_noise = 0.0;
            reset_noise += if self.reading(0) > 0.5 { -1.0 } else { 1.0 };
            reset_noise += if self.reading(1) > 0.5 { -1.0 } else { 1.0 };
            reset_noise *= reset_noise_amount * 0.025;

            let f = s.cycles * f64::from(1.0 + fm_amount * (4.0 * self.fm));
            for (k, ratio) in [1.0, 1.47f32].into_iter().enumerate() {
                let step = PhaseStep::from_cycles(f * f64::from(ratio));
                if self.phases[k].advance_past_end(step) {
                    self.laps[k] += 1;
                }
                if reset_noise_amount > 0.1 {
                    let phase = self.reading(k);
                    if phase >= 1.0 + reset_noise {
                        self.set(k, 1.0 - phase);
                    }
                } else if self.laps[k] >= 1 {
                    self.laps[k] -= 1;
                }
            }

            let mut drum = -0.1;
            drum += distorted_sine(self.reading(0)) * 0.60;
            drum += distorted_sine(self.reading(1)) * 0.25;
            drum *= self.drum_amplitude * self.drum_level.next();
            let drum = self.drum_lp.lowpass(drum);

            let noise = self.rng.unit() * self.noise_gain;
            let snare = self.snare_lp.process(noise).lowpass;
            let snare = self.snare_hp.highpass(snare);
            let snare = (snare + 0.1) * (self.snare_amplitude + self.fm) * self.snare_level.next();
            *o = snare + drum;
        }
    }

    /// Oscillator `k`'s phase as the shell reads it.
    #[inline]
    fn reading(&self, k: usize) -> f32 {
        self.laps[k] as f32 + self.phases[k].to_f32()
    }

    /// Bends oscillator `k`'s phase to `phase`, which may be below zero.
    #[inline]
    fn set(&mut self, k: usize, phase: f32) {
        let whole = phase.floor();
        self.laps[k] = whole as i32;
        self.phases[k] = Phase::from_cycles(f64::from(phase - whole));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    /// Un-triggered, with no FM to drive the shared reset line, the two
    /// shell oscillators run free and keep time.
    #[test]
    fn a_sustained_drum_keeps_exact_time() {
        let cycles = note_57();
        let settings = SyntheticSnareSettings {
            sustain: true,
            trigger: false,
            accent: 0.8,
            f0: cycles as f32,
            cycles,
            fm_amount: 0.0,
            decay: 0.5,
            snappy: 0.5,
        };
        let mut drum = SyntheticSnareDrum::new(48_000);
        run(TEN_SECONDS, |out| drum.render(&settings, out));
        assert_eq!(drum.laps, [0, 0]);
        assert_on_time("low", drum.phases[0], 0.0, cycles, TEN_SECONDS);
        let high = cycles * f64::from(1.47f32);
        assert_on_time("high", drum.phases[1], 0.0, high, TEN_SECONDS);
    }

    /// The reset line can bend a phase below zero; it reads on from there.
    #[test]
    fn a_bent_phase_reads_below_zero() {
        let mut drum = SyntheticSnareDrum::new(48_000);
        drum.set(0, -0.02);
        assert_eq!(drum.laps[0], -1);
        assert!((drum.reading(0) + 0.02).abs() < 1e-6);
        drum.set(1, 1.25);
        assert!((drum.reading(1) - 1.25).abs() < 1e-6);
    }
}
