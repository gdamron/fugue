//! What a resonator says so the development instance holding it can rest
//! (see `crate::traits::rest`): once every voice has fallen asleep (its
//! loop under the sleep level for long enough, so reset and silent) and
//! the block it last rendered has played out, it plays exactly zero until
//! struck again.
//!
//! It keeps time even then: its voices render in 24-frame blocks, and a
//! strike lands on that grid, so resting moves the grid on exactly
//! (`Skip::Exact`) with the limiter's silence. The rest of its state is at
//! rest first: no glide moving, nothing in its excitation filters, input
//! blockers or pluckers, nothing gathered or held at `audio` that would
//! strike, and silence on every output's last frame.

use super::{Resonator, AUDIO_IN, DAMPING_IN, ENGINE_BLOCK, FREQUENCY_IN, STRUM_IN};
use crate::traits::rest::{Ports, Skip};

/// Every input, by bit: what it gathers while resting must be what it
/// gathered last, so each must hold.
pub(super) const HELD: Ports = 1 << AUDIO_IN | 1 << FREQUENCY_IN | 1 << STRUM_IN | 1 << DAMPING_IN;

/// `audio`, by bit: sound into it would strike a voice.
pub(super) const AUDIO: Ports = 1 << AUDIO_IN;

impl Resonator {
    /// Whether it plays zeros and keeps nothing moving but its block grid
    /// and its limiter's silence, while its inputs hold.
    fn at_rest(&self) -> bool {
        let gathered = &self.excitation[..self.gathered];
        // What `audio` holds is gathered into every block it skips: anything
        // but silence could strike a voice there.
        let held_audio = self.inputs[AUDIO_IN][self.last_frame];
        !self.rising
            && held_audio == 0.0
            && !self.is_gliding()
            && self.ready_odd.iter().all(|&x| x == 0.0)
            && self.ready_even.iter().all(|&x| x == 0.0)
            && gathered.iter().all(|&x| x == 0.0)
            && self.voices.at_rest(self.model, !self.connected[AUDIO_IN])
            && self.played_silence()
    }

    /// Whether a control is still on its way to where it was written.
    pub(super) fn is_gliding(&self) -> bool {
        [
            &self.level,
            &self.structure,
            &self.brightness,
            &self.damping,
            &self.position,
        ]
        .iter()
        .any(|ramp| ramp.is_gliding())
    }

    /// Whether every output carried exactly zero on the last frame played:
    /// a resting instance holds what each output last carried, so a tail
    /// that ended on that frame would be held where playing on would have
    /// fallen to zero (the ready block already being silent says nothing
    /// of the frame played just before it was rendered).
    fn played_silence(&self) -> bool {
        let i = self.last_frame;
        self.odd[i] == 0.0 && self.even[i] == 0.0 && self.audio[i] == 0.0
    }

    /// Exact while at rest and every input holds; never while it sounds.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.at_rest() {
            Skip::Exact(HELD)
        } else {
            Skip::Never
        }
    }

    /// Silent while at rest and `audio` stays quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.at_rest().then_some(AUDIO)
    }

    /// Moves on by `frames` frames of held inputs: the limiter through
    /// their silence, and the block grid to where they leave it. A block
    /// rendered meanwhile would have played silence and changed nothing but
    /// the active voice's pitch and the sums it gathered; every whole block
    /// of held frames does the same as the one before. So it gathers, frame
    /// by frame from what the last frame held, the block under way, one
    /// whole block, and the block they end in: at most three blocks, in
    /// constant time.
    pub(super) fn rest_advance(&mut self, frames: u64) {
        self.limiter.advance(frames);
        let block = ENGINE_BLOCK as u64;
        let to_edge = block - self.gathered as u64;
        if frames < to_edge {
            self.gather_held(frames);
            return;
        }
        self.gather_held(to_edge);
        self.rest_block();
        let after = frames - to_edge;
        if after >= block {
            self.gather_held(block);
            self.rest_block();
        }
        self.gather_held(after % block);
    }

    /// Gathers `frames` frames of what the last frame held.
    fn gather_held(&mut self, frames: u64) {
        for _ in 0..frames {
            self.gather(self.last_frame);
        }
    }

    /// What rendering a gathered block does while every voice sleeps.
    fn rest_block(&mut self) {
        self.voices.tune_active(self.gathered_pitch());
        self.start_block();
    }
}
