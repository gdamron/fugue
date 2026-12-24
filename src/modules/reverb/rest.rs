//! What a reverb says so the development instance holding it can rest (see
//! `crate::traits::rest`), and how it retires its tail.
//!
//! It is at rest once every line and damper holds exactly zero and its
//! last frame played silence, with nothing moving: not frozen or fading
//! into or out of freeze, no change of room or decay under way, and its
//! wet, dry and width still. Then processing it changes nothing while its
//! inputs stay silent, so it is skipped as it is (`Skip::Still`). Its
//! network flushes what recirculates below 1e-20, so it gets there by
//! itself, but only seconds after anyone can hear it.
//!
//! It rings down: it tells its holder how far under its own peak it is, by
//! the loudest it wrote into its feedback network's lines and the loudest
//! it played in the last block, and asks its holder to wait the longest of
//! those lines of quiet before it retires. Every line of the network was
//! then written quiet, so a room grown afterwards reads only quiet samples;
//! and its input fell silent longer ago than a sample takes to pass the
//! diffuser, so the diffuser's lines hold only zeros. The dampers follow
//! what their lines and the input carry. Frozen, it loses nothing, so its
//! tail never falls, and a fading freeze cannot be cleared.
//!
//! Retired, its lines are emptied, in the same time however long they are
//! (see [`crate::dsp::DelayLine::clear_lazily`]), and its dampers zeroed; nothing
//! else changes.

use super::{Reverb, INPUTS, LEFT_IN, RIGHT_IN};
use crate::traits::rest::{Cleared, Ports, Skip, Tail};

/// Both inputs, by bit: sound at either enters the network (an unpatched
/// right input plays the left).
const HELD: Ports = (1 << INPUTS.len()) - 1;

/// How it answers once cleared: as it does at rest.
const CLEARED: Cleared = Cleared {
    skip: Skip::Still(HELD),
    silent_while: Some(HELD),
};

/// The shortest a tail stays quiet before it retires, in seconds.
const HOLD_SECONDS: f32 = 0.05;

/// What a reverb has rung since it last woke (its lines and dampers last
/// held only zeros), and through the last block.
#[derive(Clone, Copy, Default)]
pub(super) struct Ringing {
    /// The loudest it wrote into its network, and played, since it woke.
    held_peak: f32,
    out_peak: f32,
    /// The loudest it wrote, and played, through the last block.
    held: f32,
    out: f32,
    /// Whether sound reached an input in the last block.
    fed: bool,
    /// Frames since it last fed its diffuser or wrote its network anything
    /// but zero.
    silent: u64,
}

impl Ringing {
    /// Nothing rung, its lines holding only zeros, as built or cleared.
    pub(super) fn silent() -> Self {
        Self {
            silent: u64::MAX,
            ..Self::default()
        }
    }

    /// Through a block it wrote up to `held` into its network, fed its
    /// diffuser up to `feed` and played `outputs`; `fed` if sound reached
    /// an input.
    fn rendered(&mut self, held: f32, feed: f32, outputs: [&[f32]; 2], fed: bool) {
        let out = (outputs.iter().copied().flatten()).fold(0.0f32, |most, x| most.max(x.abs()));
        self.held = held;
        self.out = out;
        self.fed = fed;
        self.held_peak = self.held_peak.max(held);
        self.out_peak = self.out_peak.max(out);
        let frames = outputs[0].len() as u64;
        self.silent = match held == 0.0 && feed == 0.0 {
            true => self.silent.saturating_add(frames),
            false => 0,
        };
    }

    /// The nearer to its peak of what it wrote and what it played, as a
    /// fraction of that peak; infinite before it has sounded.
    fn level(&self) -> f32 {
        let under = |loudest: f32, peak: f32| match peak > 0.0 {
            true => loudest / peak,
            false if loudest > 0.0 => f32::INFINITY,
            false => 0.0,
        };
        if self.held_peak == 0.0 && self.out_peak == 0.0 {
            return f32::INFINITY;
        }
        under(self.held, self.held_peak).max(under(self.out, self.out_peak))
    }
}

impl Reverb {
    /// After a block of `frames`: notes how loud it rang, and starts a
    /// fresh tail once its lines hold only zeros.
    pub(super) fn ring(&mut self, frames: usize, feed: f32, held: f32) {
        let (left, right) = (self.inputs.block(LEFT_IN), self.inputs.block(RIGHT_IN));
        let sounds = |block: &[f32]| block[..frames].iter().any(|&x| x != 0.0);
        let fed = sounds(left) || (self.inputs.connected(RIGHT_IN) && sounds(right));
        let outputs = [
            &self.outputs.block(0)[..frames],
            &self.outputs.block(1)[..frames],
        ];
        self.ringing.rendered(held, feed, outputs, fed);
        if self.silent() {
            self.ringing = Ringing {
                fed: self.ringing.fed,
                silent: self.ringing.silent,
                ..Ringing::default()
            };
        }
    }

    /// The longest a sample stays in it, at the largest room: the longest
    /// of its network's lines, or the whole of its diffuser.
    fn longest_pass(&self) -> u64 {
        (self.network.longest_line()).max(self.diffuser.longest_pass()) as u64
    }

    /// Whether every line and damper holds exactly zero.
    fn silent(&self) -> bool {
        self.ringing.silent >= self.longest_pass()
            && self.network.dampers_silent()
            && self
                .input_filters
                .iter()
                .all(|damper| damper.state() == 0.0)
    }

    /// Whether nothing in it moves and nothing is about to enter: what it
    /// plays from now on depends only on what its lines hold.
    fn still(&self) -> bool {
        let i = self.last_frame;
        let (left, right) = (self.inputs.block(LEFT_IN), self.inputs.block(RIGHT_IN));
        !self.freeze
            && !self.listening.is_gliding()
            && self.retuning.is_settled()
            && !self.wet.is_gliding()
            && !self.dry.is_gliding()
            && !self.width.is_gliding()
            && left[i] == 0.0
            && (!self.inputs.connected(RIGHT_IN) || right[i] == 0.0)
    }

    /// Whether it plays zeros and keeps nothing moving.
    fn at_rest(&self) -> bool {
        let i = self.last_frame;
        self.still() && self.silent() && self.outputs.silent_at(i)
    }

    /// Still while at rest and both inputs hold; never while it sounds.
    pub(super) fn rest_skip(&self) -> Skip {
        match self.at_rest() {
            true => Skip::Still(HELD),
            false => Skip::Never,
        }
    }

    /// Silent while at rest and both inputs stay quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.at_rest().then_some(HELD)
    }

    /// The tail its lines hold, while they hold anything but zeros.
    pub(super) fn rest_tail(&self) -> Option<Tail> {
        if self.silent() {
            return None;
        }
        let shortest = (self.sample_rate as f32 * HOLD_SECONDS).ceil() as u64;
        Some(Tail {
            level: self.ringing.level(),
            peak: self.ringing.out_peak,
            fed: self.ringing.fed,
            hold: self.longest_pass().max(shortest),
            cleared: self.still().then_some(CLEARED),
        })
    }

    /// Empties its lines and dampers, which are all a tail is.
    pub(super) fn rest_retire(&mut self) {
        self.diffuser.clear();
        self.network.clear();
        self.emptied = true;
        self.input_filters
            .iter_mut()
            .for_each(|damper| damper.reset());
        self.ringing = Ringing::silent();
    }
}
