//! Resting (see `crate::invention::development::rest`).
//!
//! While development instances rest, the mixer skips a channel whose audio
//! is silent through the block and whose level and pan have settled: it
//! adds nothing to the mix, bit for bit, so working its level, pan law and
//! products out for every frame is wasted. Many resting voices summed by
//! one mixer would otherwise keep costing what they cost playing.
//!
//! A mixer inside a development instance also says how it rests, so the
//! instance summing several voices can rest with them: with nothing gliding
//! and no tail playing out it is still while its inputs hold, and silent
//! while its audio inputs are.

use super::Mixer;
use crate::invention::development::rest::resting_on;
use crate::traits::rest::{Ports, Skip};

impl Mixer {
    /// Marks which channels the block's mix must work out. Allocation-,
    /// lock- and free-free.
    pub(super) fn mark_audible(&mut self, frames: usize) {
        let skipping = resting_on();
        for ch in 0..self.channels {
            self.audible[ch] = !skipping
                || self.levels[ch].is_gliding()
                || self.pans[ch].is_gliding()
                || (0..frames).any(|i| {
                    // Silent audio scaled by a CV that is not a number is
                    // not silent: it mixes as it would awake.
                    let input = &self.input_state;
                    input.audio(ch, i) != 0.0
                        || input.level_cv(ch, i).is_nan()
                        || input.pan_mod(ch, i).is_nan()
                });
            if !self.audible[ch] && frames > 0 {
                // A tail leaving the channel takes the pan last heard: as
                // mixing would have, follow its pan to the block's last frame.
                let moved = self.input_state.pan_mod(ch, frames - 1);
                let pan = (self.pans[ch].value() + moved).clamp(-1.0, 1.0);
                self.pan_gains[ch].at(pan);
            }
        }
    }

    /// Nothing moves on its own: no level, pan or master gliding and no
    /// tail waiting or playing out.
    fn settled(&self) -> bool {
        !self.master.is_gliding()
            && !self.tails.playing()
            && !self.tails.waiting()
            && (0..self.channels)
                .all(|ch| !self.levels[ch].is_gliding() && !self.pans[ch].is_gliding())
    }

    /// Still while settled and every input holds (what its tails remember
    /// follows its audio); never with more inputs than a mask holds.
    pub(super) fn rest_skip(&self) -> Skip {
        let inputs = self.input_state.names().len();
        if inputs <= 64 && self.settled() {
            Skip::Still(Ports::MAX >> (64 - inputs))
        } else {
            Skip::Never
        }
    }

    /// Silent while settled and its audio inputs, the first `channels`,
    /// stay quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.settled().then(|| Ports::MAX >> (64 - self.channels))
    }
}
