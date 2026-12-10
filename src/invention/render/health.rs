//! Whether a render a host paces keeps up (see
//! [`crate::invention::render_health`]): the browser player's worklet marks
//! its engine paced; every other render is not, reads no clock and is never
//! short of time.

use super::RenderEngine;
use crate::invention::render_health::Pacing;
use crate::ForcedSlow;

/// An engine's pacing, its hook, and what it measured since the invention
/// loaded.
pub(super) struct EngineHealth {
    paced: bool,
    forced_slow: ForcedSlow,
    pacing: Pacing,
}

impl EngineHealth {
    pub(super) fn new(sample_rate: u32) -> Self {
        Self {
            paced: false,
            forced_slow: ForcedSlow::Off,
            pacing: Pacing::new(sample_rate),
        }
    }

    /// A new invention: windows start again from its first render.
    pub(super) fn loaded(&mut self, sample_rate: u32) {
        self.pacing = Pacing::new(sample_rate);
    }

    /// Whether the render is short of time.
    pub(super) fn short(&self) -> bool {
        self.pacing.short()
    }

    /// As a render starts: when, if it is measured or slowed.
    #[inline]
    pub(super) fn begin(&self) -> Option<f64> {
        self.pacing.begin(self.paced, self.forced_slow)
    }

    /// As a render of `frames` frames that [`Self::begin`] started ends.
    #[inline]
    pub(super) fn end(&mut self, started: Option<f64>, frames: usize) {
        (self.pacing).end(started, frames, self.paced, self.forced_slow);
    }
}

impl RenderEngine {
    /// Marks this render as one a device waits on (the player's worklet,
    /// rendering each quantum as it is due), or not. A paced render
    /// measures how long each render takes against the audio it makes,
    /// over windows of one second of audio, and retires tails at 60 dB
    /// while it is short of time (see [`Self::set_retire_threshold`]). Off
    /// by default: an unpaced render reads no clock and is never short of
    /// time, however slow.
    pub fn set_paced(&mut self, on: bool) {
        self.health.paced = on;
    }

    /// Whether this render is one a device waits on (see [`Self::set_paced`]).
    pub fn paced(&self) -> bool {
        self.health.paced
    }

    /// Test hook: makes each render slow on purpose (see [`ForcedSlow`]),
    /// from the next render, bounded (see [`ForcedSlow::bounded`]). A
    /// paced render measures the spin; an unpaced one only spins, and
    /// renders exactly what it would without it.
    pub fn set_forced_slow(&mut self, slow: ForcedSlow) {
        self.health.forced_slow = slow.bounded();
    }

    /// Whether the render is short of time, and its last 1 s share.
    #[cfg(test)]
    pub(crate) fn time_health(&self) -> (bool, Option<f64>) {
        (self.health.pacing.short(), self.health.pacing.share())
    }
}
