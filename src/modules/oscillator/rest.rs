//! What an oscillator says so the development instance holding it can rest
//! (see `crate::traits::rest`): it keeps time in a whole-number phase, so
//! while its pitch holds it moves on by any number of frames exactly.

use super::Oscillator;
use crate::traits::rest::{Ports, Skip};

/// `frequency` and `frequency_mod`, by bit.
const FREQUENCY: Ports = 0b01;
const FREQUENCY_MOD: Ports = 0b10;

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
        let control = if self.inputs.frequency_connected() {
            0.0
        } else {
            self.frequency
        };
        let step = match self.steady_step(control, self.fm_amount) {
            Some(step) => step,
            None => {
                let i = self.last_frame;
                self.step(self.inputs.frequency(i, control) + self.inputs.fm(i) * self.fm_amount)
            }
        };
        self.exact.advance(step.times(frames));
        self.phase = self.exact.to_f32();
    }
}
