//! What a follower says so the development instance holding it can rest
//! (see `crate::traits::rest`): once its envelope has fallen all the way
//! to zero (it flushes there below 1e-20), and while what it follows holds
//! too quiet to lift it, it plays zero and keeps no time.
//!
//! An envelope still falling, however quiet, keeps its voice awake: its
//! inaudible tail is not retired here. With the high-pass in, its filters
//! hold state of their own, so it keeps its voice awake too.

use super::{Follower, AUDIO_LEFT_IN, AUDIO_RIGHT_IN, SIDECHAIN_IN};
use crate::traits::rest::{Ports, Skip};

/// `audio_left` and `audio_right`, and `sidechain`, by bit.
const AUDIO: Ports = 1 << AUDIO_LEFT_IN | 1 << AUDIO_RIGHT_IN;
const SIDECHAIN: Ports = 1 << SIDECHAIN_IN;

impl Follower {
    /// At zero, with no setting gliding and no high-pass in.
    fn at_rest(&self) -> bool {
        self.envelope == 0.0
            && !(self.rise.is_gliding() || self.fall.is_gliding() || self.mix.is_gliding())
            && !self.highpass_wet.is_gliding()
            && self.highpass_wet.value() == 0.0
    }

    /// What it follows: the sidechain only when it is mixed in.
    fn followed(&self) -> Ports {
        if self.mix.value() == 0.0 {
            AUDIO
        } else {
            AUDIO | SIDECHAIN
        }
    }

    /// Still at rest while what it follows holds: an input that left it at
    /// zero for a frame leaves it there every frame it holds.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.at_rest() {
            Skip::Still(self.followed())
        } else {
            Skip::Never
        }
    }

    /// Silent at rest while what it follows stays quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.at_rest().then(|| self.followed())
    }
}
