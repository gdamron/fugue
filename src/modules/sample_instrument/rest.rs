//! What a sample instrument says so the development instance holding it
//! can rest (see `crate::traits::rest`): once every note has released and
//! faded, it sounds nothing and keeps no time until `gate` rises. A zone
//! level still listed as gliding lands on its target a frame later, so it
//! rests only once that list is empty. `frequency` and `velocity` are read
//! only as the gate rises, so they need not hold, and `pedal` changes
//! nothing while no note sounds: it holds only notes still sounding, and
//! reads afresh on the frame the instrument wakes.
//!
//! Its outputs must also have carried exactly zero on the last frame it
//! played: a resting instance holds what each output last carried, and a
//! sound that finished on that frame would be held where
//! playing on would have fallen to zero.

use super::SampleInstrument;
use crate::traits::rest::{Ports, Skip};

/// `gate`, by bit.
const GATE: Ports = 0b10;

impl SampleInstrument {
    /// No voice sounds or fades, no zone level glides, and no note or
    /// release waits to be taken.
    fn quiet(&self) -> bool {
        self.gliding.is_empty()
            && !self.fresh_notes
            && !self.releasing
            && !self.voices.iter().any(|voice| voice.audible())
            && self.outputs.ended_silent()
    }

    /// Still while quiet and `gate` holds; never while a note sounds.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.quiet() {
            Skip::Still(GATE)
        } else {
            Skip::Never
        }
    }

    /// Silent while quiet and `gate` stays quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.quiet().then_some(GATE)
    }
}
