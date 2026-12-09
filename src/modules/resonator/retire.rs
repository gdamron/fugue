//! A resonator rings down (see `crate::traits::rest::Tail`): struck, its
//! bodies ring until they fall under its sleep level, long after anyone
//! can hear them. It tells the development instance holding it how far
//! under its own peak it is, by what its voices hold (each body's state,
//! wherever the pickup sits and whatever its `level`) and by what it plays,
//! so the instance can retire the tail once nobody can hear it.
//!
//! Retired, it is cleared into the state it rests in once every voice has
//! fallen asleep by itself (see `super::rest`): every ringing voice put to
//! sleep as it would put itself, what strikes a voice emptied, and the
//! block it was about to play silent. Its glides, its place on the 24-frame
//! grid, the sympathetic strings' wobble and its limiter are left alone:
//! the limiter hears the cleared frames as the silence they now are.
//!
//! A tail it cannot clear without changing what is heard later keeps its
//! voice ringing: a `string` voice (its loop draws noise every frame it
//! rings), and sympathetic strings struck by the internal exciter (their
//! answering strings wobble as they ring).

use super::rest::{AUDIO, HELD};
use super::{Resonator, AUDIO_IN, ENGINE_BLOCK};
use crate::traits::rest::{Cleared, Skip, Tail};

/// How it answers once cleared: as `super::rest` answers once every voice
/// sleeps.
const CLEARED: Cleared = Cleared {
    skip: Skip::Exact(HELD),
    silent_while: Some(AUDIO),
};

/// The shortest a tail stays quiet before it retires, in seconds.
const HOLD_SECONDS: f32 = 0.05;

/// What a resonator has rung since it last woke.
#[derive(Clone, Copy, Default)]
pub(super) struct Ringing {
    /// The loudest its voices held, and played, since it last woke.
    held_peak: f32,
    played_peak: f32,
    /// The loudest its outputs carried since it last woke.
    out_peak: f32,
    /// The loudest its voices held, and played, through the last block.
    held: f32,
    played: f32,
    /// The loudest its outputs carried through the last block.
    out: f32,
    /// Whether a strum or sound at `audio` reached it in the last block, or
    /// anything struck a voice: what its filter, blocker or plucker still
    /// carries counts as much as what arrives.
    pub(super) fed: bool,
}

impl Ringing {
    /// A block starts.
    pub(super) fn begin(&mut self) {
        self.held = 0.0;
        self.played = 0.0;
        self.out = 0.0;
        self.fed = false;
    }

    /// An engine block was rendered: its voices hold up to `held` and it
    /// plays `odd` and `even`; `awake` while any voice rings.
    pub(super) fn rendered(&mut self, held: f32, odd: &[f32], even: &[f32], awake: bool) {
        if !awake {
            // Asleep: the next strike wakes it afresh.
            *self = Self {
                fed: self.fed,
                ..Self::default()
            };
            return;
        }
        let played = loudest(&[odd, even]);
        self.held = self.held.max(held);
        self.played = self.played.max(played);
        self.held_peak = self.held_peak.max(held);
        self.played_peak = self.played_peak.max(played);
    }

    /// Its outputs carried `outputs` through the block.
    pub(super) fn heard(&mut self, outputs: [&[f32]; 3]) {
        self.out = loudest(&outputs);
        self.out_peak = self.out_peak.max(self.out);
    }

    /// The nearest to its peak of what it held, what it played and what
    /// its outputs carried (after its `level` and limiter, so a level
    /// raised as it rings counts), as a fraction of that peak; infinite
    /// before it has sounded.
    fn level(&self) -> f32 {
        let under = |loudest: f32, peak: f32| match peak > 0.0 {
            true => loudest / peak,
            false if loudest > 0.0 => f32::INFINITY,
            false => 0.0,
        };
        if self.held_peak == 0.0 && self.played_peak == 0.0 {
            return f32::INFINITY;
        }
        (under(self.held, self.held_peak))
            .max(under(self.played, self.played_peak))
            .max(under(self.out, self.out_peak))
    }
}

impl Resonator {
    /// The tail it holds while a voice rings.
    pub(super) fn rest_tail(&self) -> Option<Tail> {
        if !self.voices.awake() {
            return None;
        }
        // Long enough too for what a string's loop holds to come round:
        // until it does, nothing tells it is there.
        let pass = self.voices.longest_pass() as u64;
        let hold = ((self.sample_rate * HOLD_SECONDS).ceil() as u64).max(pass);
        Some(Tail {
            level: self.ringing.level(),
            peak: self.ringing.out_peak,
            fed: self.ringing.fed,
            // A sound reaches the outputs within two engine blocks.
            hold: hold.max(2 * ENGINE_BLOCK as u64),
            cleared: self.clearable().then_some(CLEARED),
        })
    }

    /// Whether clearing it now leaves it at rest, with nothing heard
    /// later changed but the tail: nothing about to strike, nothing
    /// gliding, and no voice whose clear would change how it plays on.
    fn clearable(&self) -> bool {
        !self.rising
            && self.inputs[AUDIO_IN][self.last_frame] == 0.0
            && !self.level.is_gliding()
            && !self.structure.is_gliding()
            && !self.brightness.is_gliding()
            && !self.damping.is_gliding()
            && !self.position.is_gliding()
            && self.voices.clearable(!self.connected[AUDIO_IN])
    }

    /// Clears the tail: every voice asleep, nothing left to strike one, and
    /// the block it was about to play silent.
    pub(super) fn rest_retire(&mut self) {
        (self.voices).clear(self.model, !self.connected[AUDIO_IN]);
        self.ready_odd.fill(0.0);
        self.ready_even.fill(0.0);
        self.excitation.fill(0.0);
        self.ringing = Ringing::default();
    }
}

/// The largest magnitude in `blocks`.
fn loudest(blocks: &[&[f32]]) -> f32 {
    (blocks.iter().copied().flatten()).fold(0.0f32, |most, x| most.max(x.abs()))
}
