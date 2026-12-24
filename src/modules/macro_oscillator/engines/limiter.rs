//! Ported from Mutable Instruments' `stmlib/dsp/limiter.h` (MIT, Copyright
//! 2015 Emilie Gillet), with its coefficients moved to Fugue's sample rates.
//! See THIRD_PARTY_NOTICES.md.

use super::filters::Rate;
use crate::dsp::flush;

/// The limiter's attack and release per sample at 48 kHz, and its output
/// trim: peaks are held to the trim.
const ATTACK: f32 = 0.05;
const RELEASE: f32 = 0.000_02;
const TRIM: f32 = 0.8;

/// A peak follower that turns a loud engine down to full scale, for the
/// engines whose level swings widely with their settings.
pub(super) struct Limiter {
    peak: f32,
    attack: f32,
    release: f32,
}

impl Limiter {
    pub fn new(sample_rate: u32) -> Self {
        let rate = Rate::new(sample_rate);
        Self {
            peak: 0.5,
            attack: rate.coefficient(ATTACK),
            release: rate.coefficient(RELEASE),
        }
    }

    /// Limits `block` in place after a gain of `drive`.
    pub fn process(&mut self, drive: f32, block: &mut [f32]) {
        for o in block.iter_mut() {
            let s = *o * drive;
            let error = s.abs() - self.peak;
            self.peak += error
                * if error > 0.0 {
                    self.attack
                } else {
                    self.release
                };
            let gain = if self.peak <= 1.0 {
                1.0
            } else {
                1.0 / self.peak
            };
            *o = s * gain * TRIM;
        }
        // Once a block will do: only a peak above 1 is heard.
        self.peak = flush(self.peak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::signal::peak;

    #[test]
    fn a_sample_that_is_not_a_number_is_forgotten_by_the_next_block() {
        let mut limiter = Limiter::new(48_000);
        limiter.process(1.0, &mut [0.25, f32::NAN, 0.25]);
        let mut block = [0.25; 12];
        limiter.process(1.0, &mut block);
        assert_eq!(block, [0.25 * TRIM; 12]);
    }

    /// The loudest sample a steady `level` settles to under `drive`.
    fn settled(drive: f32, level: f32) -> f32 {
        let mut limiter = Limiter::new(48_000);
        let mut block = [0.0; 4_800];
        for (i, x) in block.iter_mut().enumerate() {
            *x = if i % 2 == 0 { level } else { -level };
        }
        limiter.process(drive, &mut block);
        peak(&block[4_000..])
    }

    #[test]
    fn it_trims_a_quiet_sound_and_holds_a_loud_one_to_the_trim() {
        assert!((settled(1.0, 0.25) - 0.2).abs() < 1e-6);
        assert!((settled(2.0, 0.25) - 0.4).abs() < 1e-6);
        assert!((settled(1.0, 8.0) - TRIM).abs() < 1e-3);
        assert!((settled(4.0, 2.0) - TRIM).abs() < 1e-3);
    }
}
