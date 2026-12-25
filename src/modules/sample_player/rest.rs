//! What a sample player says so the development instance holding it can
//! rest (see `crate::traits::rest`): once a one-shot has played through,
//! or before it first plays, it sounds nothing and keeps no time until
//! `play` rises. A looping sample keeps playing, so its voice stays awake.
//!
//! Its outputs must also have carried exactly zero on the last frame it
//! played: a resting instance holds what each output last carried, and a
//! sound or an `end` mark that finished on that frame would be held where
//! playing on would have fallen to zero.

use super::{SamplePlayer, PLAY_IN};
use crate::traits::rest::{Ports, Skip};

/// `play`, by bit.
const PLAY: Ports = 1 << PLAY_IN;

impl SamplePlayer {
    /// Neither playing nor about to mark a start.
    fn stopped(&self) -> bool {
        !self.playing && !self.pending_start_gate && self.outputs.silent_at(self.last_frame)
    }

    /// Still while stopped and `play` holds; never while it plays.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.stopped() {
            Skip::Still(PLAY)
        } else {
            Skip::Never
        }
    }

    /// Silent while stopped and `play` stays quiet: only its rise starts it.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.stopped().then_some(PLAY)
    }
}
