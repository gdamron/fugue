//! Resting and retiring (see `crate::traits::rest`).
//!
//! Silent (see `super::quiet`), with nothing gliding and every input
//! holding, the module rests (`Skip::Exact`: resting moves its frame count
//! and tick on exactly).
//!
//! Undamped, the strings ring for many seconds: a tail. It tells the
//! development instance holding it how far under its peak it is, by what
//! it sends into the strings and what it plays, so the instance can retire
//! the tail once nobody can hear it: the strings silenced as they would
//! silence themselves.

use super::{StruckString, BRIDGE_IN, INPUTS};
use crate::traits::rest::{Cleared, Ports, Skip, Tail};

/// Every input, by bit: each must hold while it rests.
const HELD: Ports = (1 << INPUTS.len()) - 1;

/// `bridge`, by bit: motion there would set the strings ringing.
const BRIDGE: Ports = 1 << BRIDGE_IN;

/// How it answers once cleared: as when the strings fell silent by
/// themselves.
const CLEARED: Cleared = Cleared {
    skip: Skip::Exact(HELD),
    silent_while: Some(BRIDGE),
};

/// The shortest a tail stays quiet before it retires, in seconds.
const HOLD_SECONDS: f32 = 0.05;

/// What it has rung since it last fell silent.
#[derive(Clone, Copy, Default)]
pub(super) struct Ringing {
    /// The most it sent into the strings, and played, since then.
    sent_peak: f32,
    out_peak: f32,
    /// The most it sent into the strings, and played, in the last block.
    sent: f32,
    out: f32,
    /// Whether the hammer struck, or the bridge moved, in the last block.
    pub fed: bool,
}

impl Ringing {
    /// A block starts.
    pub fn begin(&mut self) {
        self.sent = 0.0;
        self.out = 0.0;
        self.fed = false;
    }

    /// A frame sent at most `sent` into the strings.
    #[inline]
    pub fn sent(&mut self, sent: f32) {
        self.sent = self.sent.max(sent);
        self.sent_peak = self.sent_peak.max(sent);
    }

    /// The block played `out` at its loudest.
    fn heard(&mut self, out: f32) {
        self.out = out;
        self.out_peak = self.out_peak.max(out);
    }

    /// The nearer to its peak of what it sent and what it played, as a
    /// fraction of that peak; infinite before it has sounded.
    fn level(&self) -> f32 {
        if self.sent_peak == 0.0 {
            return f32::INFINITY;
        }
        let played = match self.out_peak > 0.0 {
            true => self.out / self.out_peak,
            false => 0.0,
        };
        (self.sent / self.sent_peak).max(played)
    }
}

impl StruckString {
    /// A block of `frames` frames was played.
    pub(super) fn heard_block(&mut self, frames: usize) {
        if frames == 0 {
            return;
        }
        self.last_frame = frames - 1;
        let out = (self.audio[..frames].iter()).fold(0.0f32, |most, x| most.max(x.abs()));
        self.ringing.heard(out);
        if self.quiet.silenced && out == 0.0 && !self.strings.hammer_flying() {
            // Silent: the next strike rings afresh.
            self.ringing = Ringing {
                fed: self.ringing.fed,
                ..Ringing::default()
            };
        }
    }

    /// Whether nothing but its frame count and tick moves while every
    /// input holds, apart from the strings.
    fn still(&self) -> bool {
        let held_bridge = self.inputs[BRIDGE_IN][self.last_frame];
        (!self.connected[BRIDGE_IN] || held_bridge == 0.0)
            && self.bridge_blocker.is_silent()
            && !self.quiet.pending()
            && !self.live_moving()
            && self.takeover_left == 0.0
            && !self.strings.hammer_flying()
    }

    /// Whether it plays exactly zero and keeps nothing moving but its
    /// frame count and tick, while its inputs hold.
    fn at_rest(&self) -> bool {
        self.quiet.silenced
            && self.out_blocker.is_silent()
            && self.still()
            && self.audio[self.last_frame] == 0.0
            && self.impact[self.last_frame] == 0.0
    }

    /// Exact while at rest and every input holds; never while it sounds.
    pub(super) fn rest_skip(&self) -> Skip {
        match self.at_rest() {
            true => Skip::Exact(HELD),
            false => Skip::Never,
        }
    }

    /// Silent while at rest and nothing moves the bridge.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.at_rest().then_some(BRIDGE)
    }

    /// Moves on by `frames` frames of held inputs: they would have played
    /// silence and moved nothing but the frame count and the tick.
    pub(super) fn rest_advance(&mut self, frames: u64) {
        self.quiet.now += frames;
        self.tick = ((self.tick as u64 + frames) % super::live::TICK as u64) as usize;
    }

    /// The tail it holds while the strings ring.
    pub(super) fn rest_tail(&self) -> Option<Tail> {
        if self.at_rest() {
            return None;
        }
        let hold = (self.sample_rate * HOLD_SECONDS).ceil() as u64;
        // Long enough too for what the strings hold to come round, and for
        // what the bridge brought to be counted.
        let pass = (self.strings.pass() + self.back) as u64;
        Some(Tail {
            level: self.ringing.level(),
            peak: self.ringing.out_peak,
            fed: self.ringing.fed,
            hold: hold.max(pass),
            cleared: self.still().then_some(CLEARED),
        })
    }

    /// Clears the tail: the strings silenced as they silence themselves,
    /// and nothing left playing.
    pub(super) fn rest_retire(&mut self) {
        self.strings.silence();
        self.quiet.silenced = true;
        self.out_blocker.reset();
        self.last_sound = 0.0;
        self.audio.fill(0.0);
        self.impact.fill(0.0);
        self.ringing = Ringing::default();
    }
}
