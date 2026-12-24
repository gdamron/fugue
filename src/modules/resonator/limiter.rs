//! Ported from Mutable Instruments' `rings/dsp/limiter.h` (MIT, Copyright
//! 2015 Emilie Gillet), adapted to Fugue's sample rates. See
//! THIRD_PARTY_NOTICES.md.

use crate::dsp::{flush, soft_clip};

/// The output limiter: a peak follower that turns the gain down when the
/// sound passes full scale, then a soft clip.
///
/// Over silent frames the peak releases in one closed-form step, taken on
/// the next frame that sounds, rather than frame by frame: a silence of any
/// length then moves on exactly in constant time ([`Limiter::advance`]),
/// as its holder resting needs. The two differ only by rounding, heard (if
/// at all) only while the peak is above full scale.
pub(super) struct Limiter {
    peak: f32,
    attack: f32,
    release: f32,
    /// Silent frames since the peak last moved, not yet released.
    silent: u64,
}

impl Limiter {
    pub(super) fn new(sample_rate: u32) -> Self {
        let scale = 48_000.0 / sample_rate.max(1) as f32;
        Self {
            peak: 0.5,
            attack: (0.05 * scale).min(1.0),
            release: (0.00002 * scale).min(1.0),
            silent: 0,
        }
    }

    /// The peak it follows.
    #[cfg(test)]
    pub(super) fn peak(&self) -> f32 {
        self.peak
    }

    /// Moves on by `frames` silent frames, as processing them would.
    pub(super) fn advance(&mut self, frames: u64) {
        self.silent = self.silent.saturating_add(frames);
    }

    /// Releases the peak over the silent frames counted so far:
    /// `(1 - release)^n` by squaring in `f64`, the same on every platform.
    fn release_silence(&mut self) {
        let mut frames = std::mem::take(&mut self.silent);
        let mut factor = 1.0 - f64::from(self.release);
        let mut kept = 1.0f64;
        while frames > 0 && kept > 0.0 {
            if frames & 1 == 1 {
                kept *= factor;
            }
            factor *= factor;
            frames >>= 1;
        }
        self.peak = flush((f64::from(self.peak) * kept) as f32);
    }

    /// Limits one stereo frame (the mono sum is kept in range too).
    #[inline]
    pub(super) fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let peak = left
            .abs()
            .max(right.abs())
            .max((left - right).abs())
            .max((left + right).abs());
        if peak == 0.0 {
            // Silence plays as silence at any gain; the peak releases when
            // the sound returns.
            self.silent += 1;
            return (left, right);
        }
        if self.silent > 0 {
            self.release_silence();
        }
        let error = peak - self.peak;
        self.peak += if error > 0.0 {
            self.attack
        } else {
            self.release
        } * error;
        self.peak = flush(self.peak);
        let gain = if self.peak <= 1.0 {
            0.8
        } else {
            0.8 / self.peak
        };
        (soft_clip(left * gain), soft_clip(right * gain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_silence_releases_to_zero_not_subnormals() {
        let mut limiter = Limiter::new(48_000);
        for _ in 0..48_000 * 120 {
            limiter.process(0.0, 0.0);
        }
        limiter.process(1.0e-30, 0.0);
        assert_eq!(limiter.peak, 0.0);
    }

    #[test]
    fn a_sample_that_is_not_a_finite_number_is_forgotten() {
        for wild in [f32::NAN, f32::INFINITY] {
            let mut limiter = Limiter::new(48_000);
            limiter.process(wild, wild);
            limiter.process(0.1, 0.0);
            let heard = limiter.process(0.1, 0.0);
            assert_eq!(heard, (soft_clip(0.1 * 0.8), 0.0), "after {wild}");
        }
    }

    #[test]
    fn moving_on_through_a_silence_is_processing_it() {
        let (mut played, mut moved) = (Limiter::new(48_000), Limiter::new(48_000));
        for limiter in [&mut played, &mut moved] {
            for n in 0..2_000 {
                limiter.process((n as f32 * 0.01).sin() * 3.0, 0.5);
            }
        }
        for _ in 0..123_457 {
            played.process(0.0, 0.0);
        }
        moved.advance(123_457);
        for n in 0..2_000 {
            let x = (n as f32 * 0.013).sin() * 2.5;
            let (a, b) = (played.process(x, -x), moved.process(x, -x));
            assert_eq!(
                (a.0.to_bits(), a.1.to_bits()),
                (b.0.to_bits(), b.1.to_bits())
            );
        }
    }

    /// One frame of silence released on its own, in `f32`.
    fn release_a_frame(peak: f32, release: f32) -> f32 {
        flush(peak + release * (0.0 - peak))
    }

    /// The gains a limiter whose peak stands at `peak` applies to `frames`
    /// frames of a steady `level`.
    fn gains(peak: f32, sample_rate: u32, level: f32, frames: usize) -> Vec<f32> {
        let mut limiter = Limiter::new(sample_rate);
        limiter.peak = peak;
        (0..frames)
            .map(|_| {
                limiter.process(level, 0.0);
                if limiter.peak <= 1.0 {
                    0.8
                } else {
                    0.8 / limiter.peak
                }
            })
            .collect()
    }

    /// Releasing a silence in one step moves the gain a limiting strike
    /// gets after it by under 1e-3 of itself, against releasing it frame
    /// by frame: peaks up to 4, silences of a frame up to 60 s.
    #[test]
    fn a_release_in_one_step_keeps_the_gain_within_a_thousandth() {
        let mut worst = 0.0f32;
        for sample_rate in [44_100, 48_000] {
            let release = Limiter::new(sample_rate).release;
            let longest = 60 * u64::from(sample_rate);
            for start in [0.5f32, 1.0, 1.3, 2.0, 4.0] {
                let (mut by_frames, mut frames, mut silence) = (start, 0u64, 1u64);
                while silence <= longest {
                    while frames < silence {
                        by_frames = release_a_frame(by_frames, release);
                        frames += 1;
                    }
                    let mut limiter = Limiter::new(sample_rate);
                    limiter.peak = start;
                    limiter.advance(silence);
                    limiter.release_silence();
                    for level in [1.2f32, 2.0, 4.0] {
                        let before = gains(by_frames, sample_rate, level, 1_000);
                        let after = gains(limiter.peak, sample_rate, level, 1_000);
                        for (a, b) in before.iter().zip(&after) {
                            worst = worst.max((a - b).abs() / a);
                        }
                    }
                    silence = if silence == longest {
                        longest + 1
                    } else {
                        (silence * 3).div_ceil(2).min(longest)
                    };
                }
            }
        }
        assert!(worst < 1.0e-3, "the gain moved by {worst:e} of itself");
    }
}
