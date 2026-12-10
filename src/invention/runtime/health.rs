//! How a running invention keeps up with its device (see
//! [`crate::invention::render_health`]).

use super::RunningInvention;
use crate::ForcedSlow;

impl RunningInvention {
    /// Test hook: makes each render slow on purpose (see [`ForcedSlow`]),
    /// from the next device callback. Lock-free. A stream a device paces
    /// measures the spin as render time, so a test can make it short of
    /// time; on one no device paces, it only spins.
    pub fn set_forced_slow(&self, slow: ForcedSlow) {
        self.health.set_forced_slow(slow);
    }

    /// Whether the render was short of time when the audio thread last
    /// published, and its last 1 s share.
    #[cfg(test)]
    pub(crate) fn time_health(&self) -> (bool, Option<f64>) {
        (self.health.short_of_time(), self.health.time_share())
    }
}
