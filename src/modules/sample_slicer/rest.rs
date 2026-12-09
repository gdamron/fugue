//! What a sample slicer says so the development instance holding it can
//! rest (see `crate::traits::rest`): once a slice has played through, or
//! before one first plays, it sounds nothing and keeps no time until
//! `play` rises.

use super::SampleSlicer;
use crate::traits::rest::{Ports, Skip};

/// `play`, by bit.
const PLAY: Ports = 0b1;

impl SampleSlicer {
    /// Still while no slice plays and `play` holds.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.playing {
            Skip::Never
        } else {
            Skip::Still(PLAY)
        }
    }

    /// Silent while no slice plays and `play` stays quiet: only its rise
    /// starts one.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        (!self.playing).then_some(PLAY)
    }
}
