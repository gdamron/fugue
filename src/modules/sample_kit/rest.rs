//! What a sample kit says so the development instance holding it can rest
//! (see `crate::traits::rest`): once every slot has played through and
//! its fades have ended, it sounds nothing and keeps no time until `play`
//! rises. `key` is read only as `play` rises, so it need not hold.
//!
//! Its outputs must also have carried exactly zero on the last frame it
//! played: a resting instance holds what each output last carried, and a
//! sound that finished on that frame would be held where
//! playing on would have fallen to zero.

use super::{SampleKit, PLAY_IN};
use crate::traits::rest::{Ports, Skip};

/// `play`, by bit.
const PLAY: Ports = 1 << PLAY_IN;

impl SampleKit {
    /// No slot sounds or fades, and no play waits to be taken.
    fn quiet(&self) -> bool {
        !self.fresh_plays
            && !self.voices.iter().any(|voice| voice.audible())
            && self.outputs.silent_at(self.last_frame)
    }

    /// Still while quiet and `play` holds; never while a slot sounds.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.quiet() {
            Skip::Still(PLAY)
        } else {
            Skip::Never
        }
    }

    /// Silent while quiet and `play` stays quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.quiet().then_some(PLAY)
    }
}
