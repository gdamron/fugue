//! Whether a render keeps up with the device it plays to.
//!
//! [`ForcedSlow`] makes renders slow on purpose, for tests: a render reads
//! the clock before and after itself only while the hook is on (never per
//! sample), spins what the hook asks, and plays exactly what it would
//! without it.

mod slowing;

pub(crate) mod live;

use crate::ForcedSlow;

use slowing::Slowing;

/// The clock a render is slowed by, in milliseconds: `Instant` natively,
/// `Date.now()` (whole milliseconds) in a browser.
#[derive(Clone, Copy, Debug)]
struct Clock {
    #[cfg(not(target_arch = "wasm32"))]
    epoch: std::time::Instant,
}

impl Clock {
    /// Control thread.
    fn new() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            epoch: std::time::Instant::now(),
        }
    }

    #[inline]
    fn now_ms(&self) -> f64 {
        #[cfg(target_arch = "wasm32")]
        {
            js_sys::Date::now()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.epoch.elapsed().as_secs_f64() * 1000.0
        }
    }
}

/// A render's slowing: what the hook owes. Built on a control thread; used
/// on the thread that renders, where it reads the clock only while the
/// hook is on and allocates, frees and locks nothing.
#[derive(Clone, Debug)]
pub(crate) struct Pacing {
    sample_rate: u32,
    clock: Clock,
    slowing: Slowing,
}

impl Pacing {
    /// Control thread.
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            clock: Clock::new(),
            slowing: Slowing::default(),
        }
    }

    /// As a render starts: when it started, if it is slowed; `None`,
    /// reading no clock, otherwise.
    #[inline]
    pub(crate) fn begin(&self, slow: ForcedSlow) -> Option<f64> {
        (slow != ForcedSlow::Off).then(|| self.clock.now_ms())
    }

    /// As a render of `frames` frames that [`Self::begin`] started ends:
    /// spins what the hook asks.
    #[inline]
    pub(crate) fn end(&mut self, started: Option<f64>, frames: usize, slow: ForcedSlow) {
        let Some(started) = started else {
            return;
        };
        let clock = self.clock;
        let rate = self.sample_rate;
        (self.slowing).spin(slow, started, frames, rate, || clock.now_ms());
    }
}

#[cfg(test)]
mod tests;
