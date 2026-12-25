//! What a gain says so the development instance holding it can rest (see
//! `crate::traits::rest`): it keeps no state but its controls' glides, so
//! while none glides it plays only what its inputs make it play.

use super::{Gain, AUDIO_IN};
use crate::traits::rest::{Ports, Skip};

/// `audio`, by bit.
const AUDIO: Ports = 1 << AUDIO_IN;

impl Gain {
    fn gliding(&self) -> bool {
        self.decibels_ramp.is_gliding() || self.depth_ramp.is_gliding() || self.sign.is_gliding()
    }

    /// Still unless a control glides.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.gliding() {
            Skip::Never
        } else {
            Skip::Still(0)
        }
    }

    /// Silent while its audio stays quiet, and no control glides: its gain
    /// is finite whatever `decibels_mod` carries.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        (!self.gliding()).then_some(AUDIO)
    }
}
