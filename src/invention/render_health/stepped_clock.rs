//! A clock for tests in place of the machine's: it moves only as it is
//! read, so what a render is measured to take does not depend on how busy
//! the machine is.

use std::cell::Cell;

/// What each read moves the clock on by: short beside the 2.7 ms a block of
/// 128 frames lasts, so a render nothing slows spends almost none of it.
const STEP_MS: f64 = 0.01;

thread_local! {
    /// The time it shows on this thread, while one is running.
    static NOW_MS: Cell<Option<f64>> = const { Cell::new(None) };
}

/// Runs in place of the machine's clock on this thread until dropped.
pub(super) struct SteppedClock(());

impl SteppedClock {
    pub(super) fn start() -> Self {
        NOW_MS.set(Some(0.0));
        Self(())
    }
}

impl Drop for SteppedClock {
    fn drop(&mut self) {
        NOW_MS.set(None);
    }
}

/// Reads the clock running on this thread, if one is.
pub(super) fn read() -> Option<f64> {
    let now = NOW_MS.get()?;
    NOW_MS.set(Some(now + STEP_MS));
    Some(now)
}
