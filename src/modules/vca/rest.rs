//! What a VCA says so the development instance holding it can rest (see
//! `crate::traits::rest`): it keeps no state but its level, so while that
//! level is not gliding it plays only what its inputs make it play.

use super::{Vca, AUDIO_IN, LEVEL_IN};
use crate::traits::rest::{Ports, Skip};

/// `audio` and `level`, by bit.
const AUDIO: Ports = 1 << AUDIO_IN;
const LEVEL: Ports = 1 << LEVEL_IN;

impl Vca {
    /// Still unless its level is gliding.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.level.is_gliding() {
            Skip::Never
        } else {
            Skip::Still(0)
        }
    }

    /// Silent while its level signal stays quiet; unpatched, while its
    /// audio stays quiet, or always at a level of zero.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        if self.inputs.connected(LEVEL_IN) {
            Some(LEVEL)
        } else if self.level.is_gliding() {
            None
        } else if self.level.value() == 0.0 {
            Some(0)
        } else {
            Some(AUDIO)
        }
    }
}
