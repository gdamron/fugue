//! Whether a render keeps up with the device it plays to, and what it does
//! when it does not.
//!
//! A *paced* render is one a device waits on: natively, a live render whose
//! backend reports [`AudioDiagnostics`](crate::AudioDiagnostics) (a real
//! output device); in a browser, a [`RenderEngine`](crate::RenderEngine) the
//! player's worklet marks paced. A paced render measures the time it takes,
//! with one clock read before and one after each render (never per sample),
//! over tumbling windows of one second of audio. It is *short of time* once
//! a window's share of its duration is over 70%, and no longer after five
//! windows in a row each under 50%.
//!
//! While short of time, tails retire at 60 dB under their own peak instead
//! of 80 (or at the configured threshold, when that is already nearer the
//! peak). Nothing else changes: no sounding voice is taken, and a render no
//! device paces (an offline render, a bench, a preview) reads no clock and
//! is never short of time. A tail found due at 60 dB in the block that
//! closes the fifth calm window is a pending retirement: it can clear in
//! the next block, after recovery, without being checked again at 80, and
//! counts as retired while not short of time; accepted as rare.
//!
//! [`ForcedSlow`] makes renders slow on purpose, for tests.

mod report;
mod slowing;
mod watch;
mod windows;

pub(crate) mod live;

pub use report::RenderReport;
pub(crate) use report::{GraphCounts, TailCount};
pub use watch::RenderHealthWatch;

use crate::invention::development::rest::retire::{threshold, RetiringScope};
use crate::ForcedSlow;

use slowing::Slowing;
use windows::TimeWindows;

/// How far under its own peak a tail falls before it retires while the
/// render is short of time, in decibels.
pub(crate) const SHORT_THRESHOLD_DB: f32 = 60.0;

/// The fractions of a tail's peak it retires at, not short of time and
/// short of time, for a render configured to retire at `decibels`.
/// Control thread: computes with `powf`.
pub(crate) fn retire_fractions(decibels: f32) -> (f32, f32) {
    (
        threshold(decibels),
        threshold(decibels.min(SHORT_THRESHOLD_DB)),
    )
}

/// The clock a render is measured by, in milliseconds: `Instant` natively,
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

/// A render's measuring and slowing: what a paced render has spent on
/// each window, whether it is short of time, and what the hook owes.
/// Built on a control thread; used on the thread that renders, where it
/// reads the clock twice a render and allocates, frees and locks nothing.
#[derive(Clone, Debug)]
pub(crate) struct Pacing {
    sample_rate: u32,
    clock: Clock,
    windows: TimeWindows,
    slowing: Slowing,
}

impl Pacing {
    /// Control thread.
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            clock: Clock::new(),
            windows: TimeWindows::new(sample_rate),
            slowing: Slowing::default(),
        }
    }

    /// Whether the render is short of time.
    pub(crate) fn short(&self) -> bool {
        self.windows.short()
    }

    /// The last completed window's share, `None` before the first.
    pub(crate) fn share(&self) -> Option<f64> {
        self.windows.share()
    }

    /// Whether measuring a render of `frames` frames would close a window.
    pub(crate) fn closes_with(&self, frames: usize) -> bool {
        self.windows.closes_with(frames as u64)
    }

    /// As a render starts: when it started, if it is measured (`paced`) or
    /// slowed; `None`, reading no clock, otherwise.
    #[inline]
    pub(crate) fn begin(&self, paced: bool, slow: ForcedSlow) -> Option<f64> {
        (paced || slow != ForcedSlow::Off).then(|| self.clock.now_ms())
    }

    /// As a render of `frames` frames that [`Self::begin`] started ends:
    /// spins what the hook asks, then, when `paced`, counts the render's
    /// time. Returns whether a window closed.
    #[inline]
    pub(crate) fn end(
        &mut self,
        started: Option<f64>,
        frames: usize,
        paced: bool,
        slow: ForcedSlow,
    ) -> bool {
        let Some(started) = started else {
            return false;
        };
        let clock = self.clock;
        let rate = self.sample_rate;
        (self.slowing).spin(slow, started, frames, rate, || clock.now_ms());
        if !paced {
            return false;
        }
        let spent = clock.now_ms() - started;
        self.windows.add(frames as u64, spent)
    }

    /// Retires tails at `fractions.1` while short of time, at `fractions.0`
    /// otherwise (see [`retire_fractions`]), on this thread until dropped.
    #[inline]
    pub(crate) fn retiring(&self, fractions: (f32, f32)) -> RetiringScope {
        let fraction = match self.short() {
            true => fractions.1,
            false => fractions.0,
        };
        RetiringScope::enter(Some(fraction))
    }
}

#[cfg(test)]
mod shrink_tests;
#[cfg(test)]
mod tests;
