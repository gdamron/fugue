//! An oscillator's frequency, ramped across each block, with the exact
//! phase step it takes each frame.
//!
//! Engines read their pitch once per block and spread a change across the
//! block, as [`BlockRamp`](crate::dsp::BlockRamp) does. This ramp keeps the
//! frequency in `f64` instead, and hands each frame the
//! [`PhaseStep`] for it, so an oscillator holding a note steps its
//! [`Phase`](crate::dsp::Phase) by exactly that note's rate, however long
//! it runs. The waveforms still read the frequency as an `f32`.

use crate::dsp::PhaseStep;

/// A frequency in cycles per sample, moving from where the last block
/// ended to each block's value in equal steps and landing on it with the
/// block's last frame.
///
/// The audio thread owns it: no locks, no allocation.
#[derive(Clone, Copy, Debug)]
pub(super) struct FrequencyRamp {
    /// The frequency the last block ended on.
    current: f64,
}

/// One frame's frequency.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frequency {
    /// Cycles per sample.
    pub cycles: f64,
    /// The phase step it takes.
    pub step: PhaseStep,
}

impl Frequency {
    /// `cycles` per sample, with its step.
    #[inline]
    pub fn new(cycles: f64) -> Self {
        Self {
            cycles,
            step: PhaseStep::from_cycles(cycles),
        }
    }

    /// The frequency as the `f32` a waveform reads.
    #[inline]
    pub fn f32(self) -> f32 {
        self.cycles as f32
    }
}

/// The frame-by-frame frequencies of one block's ramp.
#[derive(Clone, Copy, Debug)]
pub(super) struct FrequencySteps {
    start: f64,
    increment: f64,
    target: Frequency,
    /// Whether the frequency holds across the block, so every frame takes
    /// the target's step.
    holds: bool,
    frame: usize,
    frames: usize,
}

impl FrequencyRamp {
    /// A ramp resting at `cycles` per sample.
    pub fn new(cycles: f64) -> Self {
        Self { current: cycles }
    }

    /// The frequency the last block ended on, as an `f32`.
    pub fn value(&self) -> f32 {
        self.current as f32
    }

    /// Moves to `cycles` at once: for a reset, or the first block.
    pub fn snap(&mut self, cycles: f64) {
        self.current = cycles;
    }

    /// The frequencies for a block of `frames` frames heading to `target`.
    /// The last is exactly `target`; a target that is not a number is
    /// ignored, and a ramp that started from one starts again at the
    /// target.
    #[inline]
    pub fn steps(&mut self, target: f64, frames: usize) -> FrequencySteps {
        let start = self.current;
        let target = if target.is_nan() { start } else { target };
        let start = if start.is_finite() { start } else { target };
        if frames > 0 {
            self.current = target;
        }
        FrequencySteps {
            start,
            increment: (target - start) / frames.max(1) as f64,
            target: Frequency::new(target),
            holds: start == target,
            frame: 0,
            frames,
        }
    }
}

impl Iterator for FrequencySteps {
    type Item = Frequency;

    #[inline]
    fn next(&mut self) -> Option<Frequency> {
        if self.frame >= self.frames {
            return None;
        }
        self.frame += 1;
        Some(if self.holds || self.frame == self.frames {
            self.target
        } else {
            // From the start each time, so rounding never accumulates.
            Frequency::new(self.start + self.increment * self.frame as f64)
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.frames - self.frame;
        (left, Some(left))
    }
}

impl ExactSizeIterator for FrequencySteps {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_frequency_takes_its_exact_step_every_frame() {
        let mut ramp = FrequencyRamp::new(220.0 / 48_000.0);
        let exact = PhaseStep::from_cycles(220.0 / 48_000.0);
        assert!(ramp.steps(220.0 / 48_000.0, 12).all(|f| f.step == exact));
    }

    #[test]
    fn a_change_spreads_evenly_and_lands_on_the_target() {
        let mut ramp = FrequencyRamp::new(0.0);
        let frames: Vec<Frequency> = ramp.steps(0.012, 12).collect();
        for (i, f) in frames.iter().enumerate() {
            assert!((f.cycles - 0.001 * (i + 1) as f64).abs() < 1e-15);
        }
        assert_eq!(frames[11].step, PhaseStep::from_cycles(0.012));
        assert_eq!(ramp.value(), 0.012);
        // An empty block goes nowhere.
        assert_eq!(ramp.steps(0.5, 0).count(), 0);
        assert_eq!(ramp.value(), 0.012);
    }

    #[test]
    fn values_that_are_not_numbers_do_not_stick() {
        let mut ramp = FrequencyRamp::new(0.01);
        assert!(ramp.steps(f64::NAN, 4).all(|f| f.cycles == 0.01));
        ramp.snap(f64::NAN);
        assert!(ramp.steps(0.02, 4).all(|f| f.cycles == 0.02));
    }
}
