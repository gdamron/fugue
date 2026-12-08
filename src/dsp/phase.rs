//! A phase that keeps exact time however long it runs.
//!
//! [`Phase`] holds a position in a cycle as a wrapping `u64` fraction of
//! it, and [`PhaseStep`] the amount it moves each sample. Adding a step is
//! exact whole-number arithmetic, so a phase never drifts the way an `f32`
//! or `f64` accumulator does (each addition of a float rounds, and the
//! rounding repeats every cycle, so it adds up). The only error is in the
//! step itself, computed in `f64` from a frequency: under 2^-53 of the
//! step, about 1e-11 cycles over ten minutes at audio rates.
//!
//! The step wraps rather than saturates: a negative step (through-zero
//! FM, a rate run backwards) runs the phase backwards, and a step of more
//! than a cycle a sample keeps only its fraction, as a float phase wrapped
//! with `floor` would.
//!
//! Moving a phase on by `n` steps at once is exact too
//! (`phase.advance(step.times(n))`), which is what lets a voice that slept
//! land where it would have been had it kept running.

/// One cycle in phase units: 2^64.
const CYCLE: f64 = 18_446_744_073_709_551_616.0;
/// Half a cycle in phase units: 2^63, the edge of `i64`.
const HALF_CYCLE: f64 = 9_223_372_036_854_775_808.0;

/// A position in a cycle, as a wrapping fraction of it: `0` is the start
/// and `u64::MAX` is a hair short of the end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Phase(u64);

impl Phase {
    /// The start of a cycle.
    pub const ZERO: Self = Self(0);

    /// The phase `cycles` into a cycle, wrapped into one cycle (so `1.25`
    /// and `-0.75` are both a quarter in). A non-finite value is zero.
    #[inline]
    pub fn from_cycles(cycles: f64) -> Self {
        Self(wrap(cycles))
    }

    /// The phase as a fraction of a cycle, in `[0, 1)`.
    #[inline]
    pub fn cycles(self) -> f64 {
        // The top 53 bits fit an `f64` exactly, so this never rounds to 1.
        (self.0 >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// The phase as an `f32` fraction of a cycle, in `[0, 1)`, for a
    /// waveform to read.
    #[inline]
    pub fn to_f32(self) -> f32 {
        // The top 24 bits fit an `f32` exactly, so this never rounds to 1.
        (self.0 >> 40) as f32 * (1.0 / (1u32 << 24) as f32)
    }

    /// Moves the phase on by `step`.
    #[inline]
    pub fn advance(&mut self, step: PhaseStep) {
        self.0 = self.0.wrapping_add(step.0);
    }

    /// Moves the phase on by `step`, returning whether it passed the end
    /// of a cycle going forward (a step read as a forward fraction of a
    /// cycle, so meant for steps that never run backwards).
    #[inline]
    pub fn advance_past_end(&mut self, step: PhaseStep) -> bool {
        let (next, wrapped) = self.0.overflowing_add(step.0);
        self.0 = next;
        wrapped
    }

    /// The phase `step` further on, leaving this one where it is.
    #[inline]
    #[must_use]
    pub fn plus(self, step: PhaseStep) -> Self {
        Self(self.0.wrapping_add(step.0))
    }
}

/// How far a [`Phase`] moves each sample, as a wrapping fraction of a
/// cycle: a step past half a cycle is the same as one that far short of a
/// whole cycle, so a negative step is a large one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PhaseStep(u64);

impl PhaseStep {
    /// No movement.
    pub const ZERO: Self = Self(0);

    /// The step that moves `cycles` of a cycle, wrapped into one cycle
    /// (`1.3` moves `0.3`, `-0.1` moves back a tenth). A non-finite value
    /// does not move.
    #[inline]
    pub fn from_cycles(cycles: f64) -> Self {
        Self(wrap(cycles))
    }

    /// The step `frequency` Hz takes each sample at `sample_rate`.
    #[inline]
    pub fn per_sample(frequency: f64, sample_rate: f64) -> Self {
        Self::from_cycles(frequency / sample_rate)
    }

    /// The step as a signed fraction of a cycle, in `[-0.5, 0.5]` (a step
    /// a hair short of half a cycle rounds to it).
    #[inline]
    pub fn cycles(self) -> f64 {
        self.0 as i64 as f64 / CYCLE
    }

    /// The step `n` of these take together, exactly.
    #[inline]
    #[must_use]
    pub fn times(self, n: u64) -> Self {
        Self(self.0.wrapping_mul(n))
    }
}

/// `cycles` as a wrapping fraction of 2^64. Below half a cycle either way
/// (every audible rate) it is one scale and one cast; past that, the
/// fraction is kept first so a cast never saturates.
#[inline]
fn wrap(cycles: f64) -> u64 {
    let scaled = cycles * CYCLE;
    if scaled.abs() < HALF_CYCLE {
        // Exact to the cast: a power-of-two scale does not round.
        return scaled as i64 as u64;
    }
    // A NaN or infinity fails every comparison below and casts to zero.
    let fraction = cycles - cycles.floor();
    let scaled = fraction * CYCLE;
    if scaled >= CYCLE {
        // A tiny negative fraction rounds up to a whole cycle: the start.
        0
    } else {
        scaled as u64
    }
}

#[cfg(test)]
#[path = "phase_tests.rs"]
mod tests;
