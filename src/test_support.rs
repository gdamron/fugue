//! Helpers shared by tests.

pub(crate) mod dial;
pub(crate) mod edits;
pub(crate) mod host_dial;
pub(crate) mod ledger;
pub(crate) mod levels;
#[cfg(unix)]
pub(crate) mod program;
pub(crate) mod requests;
pub(crate) mod rester;
pub(crate) mod ringer;
pub(crate) mod sampler;
pub(crate) mod table;
pub(crate) mod tabler;
pub(crate) mod tape;
pub(crate) mod tone;
pub(crate) mod wav;

use std::thread;
use std::time::{Duration, Instant};

/// Upper bound for a test waiting on a background thread: an audio worker,
/// a script thread, or a child process.
///
/// On a heavily loaded machine those can take seconds to get scheduled or
/// start. Waits poll the real condition and return as soon as it holds, so
/// this bound only matters when a test is about to fail anyway.
pub(crate) const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Polls `condition` until it holds or [`WAIT_TIMEOUT`] elapses, returning
/// whether it held.
pub(crate) fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// The largest change between neighbouring samples of `signal`: a click is
/// one far above what the signal itself makes.
pub(crate) fn largest_step(signal: &[f32]) -> f32 {
    signal
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}
