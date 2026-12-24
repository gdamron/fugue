//! What a delay says so the development instance holding it can rest (see
//! `crate::traits::rest`), and how it retires its tail.
//!
//! It is at rest once its line holds nothing but zeros and its last frame
//! played silence, with nothing moving: no hold heard or fading, the read
//! heads where the controls ask, the feedback still. Then processing it
//! changes nothing while `audio` stays silent and the tempo holds, so it
//! is skipped as it is (`Skip::Still`). A `time_mod` input only moves its
//! reads over that silence.
//!
//! With feedback it rings down: each repeat quieter than the last, it
//! reaches zero only long after anyone can hear it. It tells its holder how
//! far under its own peak it is, by the loudest it wrote into its line and
//! the loudest it played in the last block, and asks its holder to wait
//! the line's whole length of quiet before it retires: by then every
//! sample still in the line was written quiet, so a change of `time` or a
//! `time_mod` sweep can only read quiet ones. While hold is heard the line
//! stops recording and keeps what it held, so it says the line is as loud
//! as its peak, and a held tail never retires.
//!
//! Retired, its line is emptied, which takes the same time however long it
//! is (see [`crate::dsp::DelayLine::clear_lazily`]), and nothing else changes: its
//! heads, feedback, hold, controls and write position stay as they were.

use super::{Delay, AUDIO_IN, BPM_IN, TIME_MOD_IN};
use crate::traits::rest::{Cleared, Ports, Skip, Tail};

/// `audio`, by bit: sound into it is written into the line.
const AUDIO: Ports = 1 << AUDIO_IN;

/// `audio` and `bpm`, by bit: a new tempo moves the read heads, so it must
/// hold too.
const HELD: Ports = AUDIO | 1 << BPM_IN;

/// How it answers once cleared: as it does at rest.
const CLEARED: Cleared = Cleared {
    skip: Skip::Still(HELD),
    silent_while: Some(AUDIO),
};

/// The shortest a tail stays quiet before it retires, in seconds.
const HOLD_SECONDS: f64 = 0.05;

/// What a delay has rung since it last woke (its line last held only
/// zeros), and through the blocks since its holder last asked.
#[derive(Clone, Copy, Default)]
pub(super) struct Ringing {
    /// The loudest it wrote into its line, and played, since it last woke.
    held_peak: f32,
    out_peak: f32,
    /// The loudest it wrote, and played, since its holder last asked.
    held: f32,
    out: f32,
    /// Whether sound reached `audio` since its holder last asked.
    fed: bool,
}

impl Ringing {
    /// Its holder asked: what follows is a fresh block.
    fn begin(&mut self) {
        self.held = 0.0;
        self.out = 0.0;
        self.fed = false;
    }

    /// The loudest it wrote into its line in a run of frames.
    fn wrote(&mut self, loudest: f32) {
        self.held = self.held.max(loudest);
        self.held_peak = self.held_peak.max(self.held);
    }

    /// `audio` carried `input`.
    pub(super) fn fed_by(&mut self, input: &[f32]) {
        self.fed |= input.iter().any(|&x| x != 0.0);
    }

    /// It played `out`.
    pub(super) fn played(&mut self, out: &[f32]) {
        let loudest = out.iter().fold(0.0f32, |most, x| most.max(x.abs()));
        self.out = self.out.max(loudest);
        self.out_peak = self.out_peak.max(self.out);
    }

    /// The nearer to its peak of what it wrote and what it played, as a
    /// fraction of that peak; the line counts as at its peak while
    /// `holding`; infinite before it has sounded.
    fn level(&self, holding: bool) -> f32 {
        let under = |loudest: f32, peak: f32| match peak > 0.0 {
            true => loudest / peak,
            false if loudest > 0.0 => f32::INFINITY,
            false => 0.0,
        };
        if self.held_peak == 0.0 && self.out_peak == 0.0 {
            return f32::INFINITY;
        }
        let held = if holding { self.held_peak } else { self.held };
        under(held, self.held_peak).max(under(self.out, self.out_peak))
    }
}

impl Delay {
    /// Starts a run of frames: a fresh block for what it tells its holder
    /// if the holder asked since the last, and a fresh tail if its line
    /// holds only zeros.
    pub(super) fn begin_ringing(&mut self) {
        if self.asked.replace(false) {
            self.ringing.begin();
        }
        if self.line_silent() {
            self.ringing = Ringing {
                fed: self.ringing.fed,
                ..Ringing::default()
            };
        }
    }

    /// Notes the `count` samples a run of frames wrote into the line, read
    /// back from it once the run ends: a scan of the newest samples costs
    /// less than noting each write as the frames run.
    pub(super) fn wrote(&mut self, count: usize) {
        let count = count.min(self.line.len());
        let (older, newer) = self.line.newest(count);
        let loudest = |run: &[f32]| run.iter().fold(0.0f32, |most, x| most.max(x.abs()));
        self.ringing.wrote(loudest(older).max(loudest(newer)));
        let quiet = |run: &[f32]| run.iter().rev().take_while(|&&x| x == 0.0).count();
        let trailing = match quiet(newer) {
            all if all == newer.len() => all + quiet(older),
            some => some,
        };
        self.silent_writes = match trailing == count {
            true => self.silent_writes.saturating_add(count),
            false => trailing,
        };
    }

    /// Whether every sample in the line is zero.
    fn line_silent(&self) -> bool {
        self.silent_writes >= self.line.len()
    }

    /// Whether nothing in it moves and nothing is about to be written:
    /// what it plays from now on depends only on what its line holds. A
    /// run plays the tempo of its first frame, so a patched tempo must end
    /// the run where it began: one that moved on its last frame has yet
    /// to move the heads.
    fn still(&self) -> bool {
        let bpm = self.inputs.block(BPM_IN);
        self.heard
            && self.emitted == 0
            && self.inputs.at(AUDIO_IN, self.last_frame) == 0.0
            && (!self.inputs.connected(BPM_IN) || bpm[self.last_frame] == bpm[0])
            && self.hold.released()
            && self.heads.settled()
            && !self.feedback.is_gliding()
    }

    /// Whether a clear changes nothing anyone could hear: it is still, and
    /// its loop cannot grow a quiet tail back as loud as the line can hold.
    /// A read between samples never amplifies while it stays put, but one
    /// that a patched `time_mod` moves every frame can by up to 1.25 (the
    /// cubic's weights at its midpoint), so a modulated loop must keep its
    /// feedback under 0.8.
    fn clearable(&self) -> bool {
        let moving = self.inputs.connected(TIME_MOD_IN) && self.time_mod_depth != 0.0;
        let gain = if moving { 1.25 } else { 1.0 };
        self.still() && self.feedback.value().abs() * gain < 1.0
    }

    /// Whether it plays zeros and keeps nothing moving.
    fn at_rest(&self) -> bool {
        self.still() && self.line_silent() && self.outputs.silent_at(self.last_frame)
    }

    /// Still while at rest and `audio` and `bpm` hold; never while it
    /// sounds.
    pub(super) fn rest_skip(&self) -> Skip {
        match self.at_rest() {
            true => Skip::Still(HELD),
            false => Skip::Never,
        }
    }

    /// Silent while at rest and `audio` stays quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.at_rest().then_some(AUDIO)
    }

    /// The tail its line holds, while it holds anything but zeros.
    pub(super) fn rest_tail(&self) -> Option<Tail> {
        self.asked.set(true);
        if self.line_silent() {
            return None;
        }
        let shortest = (self.sample_rate * HOLD_SECONDS).ceil() as u64;
        Some(Tail {
            level: self.ringing.level(!self.hold.released()),
            peak: self.ringing.out_peak,
            fed: self.ringing.fed,
            hold: (self.line.len() as u64).max(shortest),
            cleared: self.clearable().then_some(CLEARED),
        })
    }

    /// Empties the line, which is all a tail is.
    pub(super) fn rest_retire(&mut self) {
        self.line.clear_lazily();
        self.silent_writes = self.line.len();
        self.ringing = Ringing::default();
    }
}
