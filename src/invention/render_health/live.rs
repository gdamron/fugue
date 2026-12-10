//! Render health on a live stream: the render function a backend calls
//! measures and slows itself, and publishes what it finds through atomics
//! a control thread reads.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::{retire_fractions, Pacing};
use crate::invention::development::rest::retire::DEFAULT_THRESHOLD_DB;
use crate::modules::dac::ForcedSlowCell;
use crate::ForcedSlow;

/// No share measured yet (a NaN no division gives).
const NO_SHARE: u64 = u64::MAX;

/// What a live render shares with control threads: the hook they set, and
/// what the audio thread last published. Atomics only.
#[derive(Debug)]
pub(crate) struct LiveHealth {
    forced_slow: ForcedSlowCell,
    short: AtomicBool,
    /// The last completed window's share, as `f64` bits.
    share: AtomicU64,
}

impl Default for LiveHealth {
    fn default() -> Self {
        Self {
            forced_slow: ForcedSlowCell::default(),
            short: AtomicBool::new(false),
            share: AtomicU64::new(NO_SHARE),
        }
    }
}

impl LiveHealth {
    /// Sets the hook, bounded (see [`ForcedSlow::bounded`]), from the next
    /// render. Control thread.
    pub(crate) fn set_forced_slow(&self, slow: ForcedSlow) {
        self.forced_slow.set(slow.bounded());
    }

    /// Whether the render was short of time when it last published.
    #[cfg(test)]
    pub(crate) fn short_of_time(&self) -> bool {
        self.short.load(Ordering::Relaxed)
    }

    /// The last completed window's share, `None` before the first or when
    /// no device paces the render.
    #[cfg(test)]
    pub(crate) fn time_share(&self) -> Option<f64> {
        match self.share.load(Ordering::Relaxed) {
            NO_SHARE => None,
            bits => Some(f64::from_bits(bits)),
        }
    }
}

/// The audio thread's side: owned by the render function.
pub(crate) struct LiveRender {
    health: Arc<LiveHealth>,
    paced: bool,
    pacing: Pacing,
    /// The fractions of its peak a tail retires at, not short and short.
    fractions: (f32, f32),
}

impl LiveRender {
    /// For a stream at `sample_rate`, `paced` when a device waits on it.
    /// Control thread, before the stream starts.
    pub(crate) fn new(health: Arc<LiveHealth>, sample_rate: u32, paced: bool) -> Self {
        Self {
            health,
            paced,
            pacing: Pacing::new(sample_rate),
            fractions: retire_fractions(DEFAULT_THRESHOLD_DB),
        }
    }

    /// Runs `render`, which renders `frames` frames, retiring tails at the
    /// threshold for whether the render is short of time; then slows it as
    /// the hook asks and, when paced, measures it, publishing a window's
    /// result as it closes. Audio thread: two clock reads when measured or
    /// slowed, none otherwise; nothing allocated, freed or locked.
    #[inline]
    pub(crate) fn render(&mut self, frames: usize, render: impl FnOnce()) {
        let slow = self.health.forced_slow.get();
        let started = self.pacing.begin(self.paced, slow);
        {
            let _retiring = self.pacing.retiring(self.fractions);
            render();
        }
        if self.pacing.end(started, frames, self.paced, slow) {
            let share = self.pacing.share().map_or(NO_SHARE, f64::to_bits);
            self.health.share.store(share, Ordering::Relaxed);
            (self.health.short).store(self.pacing.short(), Ordering::Relaxed);
        }
    }
}
