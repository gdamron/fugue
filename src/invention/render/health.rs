//! Whether a render a host paces keeps up (see
//! [`crate::invention::render_health`]): the browser player's worklet marks
//! its engine paced; every other render is not.

use super::RenderEngine;
use crate::invention::render_health::Pacing;
use crate::ForcedSlow;

/// An engine's pacing and its hook.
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

    /// A new invention: the hook's spin starts afresh.
    pub(super) fn loaded(&mut self, sample_rate: u32) {
        self.pacing = Pacing::new(sample_rate);
    }

    /// As a render starts: when, if it is slowed.
    #[inline]
    pub(super) fn begin(&self) -> Option<f64> {
        self.pacing.begin(self.forced_slow)
    }

    /// As a render of `frames` frames that [`Self::begin`] started ends.
    #[inline]
    pub(super) fn end(&mut self, started: Option<f64>, frames: usize) {
        (self.pacing).end(started, frames, self.forced_slow);
    }
}

impl RenderEngine {
    /// Marks this render as one a device waits on (the player's worklet,
    /// rendering each quantum as it is due), or not. Off by default.
    pub fn set_paced(&mut self, on: bool) {
        self.health.paced = on;
    }

    /// Whether this render is one a device waits on (see [`Self::set_paced`]).
    pub fn paced(&self) -> bool {
        self.health.paced
    }

    /// Test hook: makes each render slow on purpose (see [`ForcedSlow`]),
    /// from the next render, bounded (see [`ForcedSlow::bounded`]). The
    /// render only spins, and renders exactly what it would without it.
    pub fn set_forced_slow(&mut self, slow: ForcedSlow) {
        self.health.forced_slow = slow.bounded();
    }
}
