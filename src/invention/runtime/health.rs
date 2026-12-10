//! How a running invention keeps up with its device (see
//! [`crate::invention::render_health`]).

use super::RunningInvention;
use crate::ForcedSlow;

impl RunningInvention {
    /// Test hook: makes each render slow on purpose (see [`ForcedSlow`]),
    /// from the next device callback. Lock-free. The render only spins: it
    /// plays what it would without the hook.
    pub fn set_forced_slow(&self, slow: ForcedSlow) {
        self.health.set_forced_slow(slow);
    }
}
