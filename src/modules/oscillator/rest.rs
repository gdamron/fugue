//! What an oscillator says so the development instance holding it can rest
//! (see `crate::traits::rest`): it keeps time in a whole-number phase, so
//! while its pitch holds it moves on by any number of frames exactly.

use super::{Oscillator, FREQUENCY_IN, FREQUENCY_MOD_IN};
use crate::traits::rest::{Ports, Skip};

/// `frequency` and `frequency_mod`, by bit.
const FREQUENCY: Ports = 1 << FREQUENCY_IN;
const FREQUENCY_MOD: Ports = 1 << FREQUENCY_MOD_IN;

impl Oscillator {
    /// Exact while its pitch holds: the frequency it reads, and the FM
    /// when it has any depth.
    pub(super) fn rest_skip(&self) -> Skip {
        let fm = if self.fm_amount == 0.0 {
            0
        } else {
            FREQUENCY_MOD
        };
        Skip::Exact(FREQUENCY | fm)
    }

    /// Moves the phase on by `frames` steps of the pitch its last frame
    /// played, in one step.
    pub(super) fn rest_advance(&mut self, frames: u64) {
        let step = self
            .steady_step()
            .unwrap_or_else(|| self.step_at(self.last_frame));
        self.exact.advance(step.times(frames));
        self.phase = self.exact.to_f32();
    }
}
