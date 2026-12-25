//! What a sample slicer says so the development instance holding it can
//! rest (see `crate::traits::rest`): once a slice has played through, or
//! before one first plays, it sounds nothing and keeps no time until
//! `play` rises.
//!
//! Its outputs must also have carried exactly zero on the last frame it
//! played: a resting instance holds what each output last carried, and a
//! sound or an `end` mark that finished on that frame would be held where
//! playing on would have fallen to zero.

use super::{SampleSlicer, PLAY_IN};
use crate::traits::rest::{Ports, Skip};

/// `play`, by bit.
const PLAY: Ports = 1 << PLAY_IN;

impl SampleSlicer {
    /// No slice plays, and the last frame played ended silent.
    fn stopped(&self) -> bool {
        !self.playing && self.outputs.silent_at(self.last_frame)
    }

    /// Still while no slice plays and `play` holds.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.stopped() {
            Skip::Still(PLAY)
        } else {
            Skip::Never
        }
    }

    /// Silent while no slice plays and `play` stays quiet: only its rise
    /// starts one.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.stopped().then_some(PLAY)
    }
}
