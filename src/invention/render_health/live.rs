//! Render health on a live stream: the render function a backend calls
//! slows itself as the hook a control thread sets asks.

use std::sync::Arc;

use super::Pacing;
use crate::modules::dac::ForcedSlowCell;
use crate::ForcedSlow;

/// What a live render shares with control threads: the hook they set.
/// Atomics only.
#[derive(Debug, Default)]
pub(crate) struct LiveHealth {
    forced_slow: ForcedSlowCell,
}

impl LiveHealth {
    /// Sets the hook, bounded (see [`ForcedSlow::bounded`]), from the next
    /// render. Control thread.
    pub(crate) fn set_forced_slow(&self, slow: ForcedSlow) {
        self.forced_slow.set(slow.bounded());
    }
}

/// The audio thread's side: owned by the render function.
pub(crate) struct LiveRender {
    health: Arc<LiveHealth>,
    pacing: Pacing,
}

impl LiveRender {
    /// For a stream at `sample_rate`. Control thread, before the stream
    /// starts.
    pub(crate) fn new(health: Arc<LiveHealth>, sample_rate: u32) -> Self {
        Self {
            health,
            pacing: Pacing::new(sample_rate),
        }
    }

    /// Runs `render`, which renders `frames` frames, then slows it as the
    /// hook asks. Audio thread: two clock reads while the hook is on, none
    /// otherwise; nothing allocated, freed or locked.
    #[inline]
    pub(crate) fn render(&mut self, frames: usize, render: impl FnOnce()) {
        let slow = self.health.forced_slow.get();
        let started = self.pacing.begin(slow);
        render();
        self.pacing.end(started, frames, slow);
    }
}
