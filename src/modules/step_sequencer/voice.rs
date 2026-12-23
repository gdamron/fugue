//! The mono voice the step and cell sequencers play their steps on: one
//! frequency, gate and velocity, with held steps bridged across clock edges
//! and grace chains played ahead of the notes they decorate.
//!
//! A sequencer decides which step each clock edge plays and hands it over as
//! a [`StepCue`]; the voice does the rest a sample at a time, without
//! allocating.

use super::grace::{
    clamp_per_grace, release_gap, GracePlayer, DEFAULT_GRACE_DURATION, DEFAULT_GRACE_VELOCITY,
};
use super::{GraceChain, Step, DEFAULT_GATE_LENGTH, DEFAULT_ROOT_NOTE};
use crate::music::Note;

/// A step as a clock edge starts it.
pub(crate) struct StepCue {
    pub step: Step,
    /// How much of the step its gate sounds for, unless `bridges`.
    pub gate_length: f32,
    /// The step after it is held: the gate stays high across the next edge,
    /// so the held step never sees a release and re-attacks.
    pub bridges: bool,
    /// The step whose grace chain may sound at this step's tail, if any.
    pub next: Option<Step>,
    /// Whether a gate high on the sample before this edge counts as still
    /// high, though a reset on the edge itself has silenced it.
    pub counts_silenced_gate: bool,
}

/// What the voice sounds for one sample.
pub(crate) struct Sounding {
    /// In Hz, 0 with no note.
    pub frequency: f32,
    pub gate: bool,
    /// Velocity of the latest attack, a grace's or a note's. It changes only
    /// as the gate rises, so a ringing tail never hears it move; 1 at first.
    pub velocity: f32,
}

/// The output gate of a note.
#[derive(Clone, Copy)]
enum Gate {
    /// High for this many more samples.
    Timed(u32),
    /// High across the next clock edge into a held step, or until
    /// [`StepVoice::bridge_expired`].
    Bridged,
}

impl Gate {
    const LOW: Self = Self::Timed(0);

    fn is_high(self) -> bool {
        !matches!(self, Self::Timed(0))
    }

    /// The gate, `samples` shorter.
    fn shortened(self, samples: u32) -> Self {
        match self {
            Self::Timed(left) => Self::Timed(left.saturating_sub(samples)),
            Self::Bridged => Self::Bridged,
        }
    }

    /// The gate, low after `samples` at the latest.
    fn capped(self, samples: u32) -> Self {
        match self {
            Self::Timed(left) => Self::Timed(left.min(samples)),
            Self::Bridged => Self::Bridged,
        }
    }
}

/// The next step's grace chain, waiting to sound at the current step's tail.
#[derive(Clone, Copy)]
struct UpcomingChain {
    chain: GraceChain,
    velocity: f32,
    per_grace: u32,
    /// Samples until its first onset; never 0.
    starts_in: u32,
}

impl UpcomingChain {
    /// Samples the note before may still sound, for the chain's first onset
    /// to be a rising edge.
    fn room_before(&self) -> u32 {
        self.starts_in.saturating_sub(release_gap(self.per_grace))
    }
}

/// A note waiting for the grace chain ahead of it to end.
#[derive(Clone, Copy)]
struct Principal {
    note: i8,
    velocity: f32,
    gate: Gate,
}

/// The voice: the controls it plays by, its clock, and what sounds.
pub(crate) struct StepVoice {
    sample_rate: f32,
    /// The MIDI note a step's offset counts from.
    pub root_note: u8,
    /// The gate length of a step that sets none, as a share of the step.
    pub gate_length: f32,
    /// Whether the sequencer plays through once rather than looping.
    pub one_shot: bool,
    /// A grace's velocity as a share of its principal's.
    pub grace_velocity: f32,
    /// Whether graces start on the beat, delaying the principal, rather
    /// than taking the end of the step before.
    pub grace_on_beat: bool,
    /// Samples a grace lasts, unless the step is too short for its chain.
    grace_samples: u32,

    /// The step length in samples: measured between clock edges, or handed
    /// over in `step_hint`.
    step_samples: u32,
    /// Counted in 64 bits, so a clock that stops never runs it over.
    since_edge: u64,
    clocked: bool,
    step_hint: Option<u32>,

    note: Option<i8>,
    velocity: f32,
    gate: Gate,
    /// Forces the gate low for the current sample: a new note starts while
    /// the last one's gate is still high (its step's length was
    /// over-estimated, as before the second clock edge or in a sudden
    /// accelerando), and only a release edge retriggers an envelope.
    retrigger_dip: bool,
    /// The gate sounded on the last sample.
    gate_was_high: bool,
    attack_velocity: f32,

    graces: GracePlayer,
    upcoming: Option<UpcomingChain>,
    /// The upcoming step's chain has started, so the step must not play it
    /// again, whatever the placement is by then. An edge that comes before the
    /// chain starts leaves this false, and the chain then plays on the beat.
    chain_started: bool,
    deferred: Option<Principal>,
}

impl StepVoice {
    pub fn new(sample_rate: u32) -> Self {
        // Its notes' frequencies are read on the audio thread.
        crate::music::force_frequencies();
        let mut voice = Self {
            sample_rate: sample_rate as f32,
            root_note: DEFAULT_ROOT_NOTE,
            gate_length: DEFAULT_GATE_LENGTH,
            one_shot: false,
            grace_velocity: DEFAULT_GRACE_VELOCITY,
            grace_on_beat: false,
            grace_samples: 0,
            step_samples: sample_rate / 2,
            since_edge: 0,
            clocked: false,
            step_hint: None,
            note: None,
            velocity: 1.0,
            gate: Gate::LOW,
            retrigger_dip: false,
            gate_was_high: false,
            attack_velocity: 1.0,
            graces: GracePlayer::idle(),
            upcoming: None,
            chain_started: false,
            deferred: None,
        };
        voice.set_grace_duration(DEFAULT_GRACE_DURATION);
        voice
    }

    /// Sets how long each grace lasts, in seconds.
    pub fn set_grace_duration(&mut self, seconds: f32) {
        self.grace_samples = (seconds * self.sample_rate) as u32;
    }

    /// Takes the clock's step length from the next edge on, in place of the
    /// gap that edge closes: a tempo change within the gap would make it
    /// neither the old length nor the new. Until then the step under way
    /// keeps its length.
    pub fn expect_step(&mut self, samples: u32) {
        self.step_hint = Some(samples);
    }

    /// Takes a clock edge, measuring the step it ends. Returns whether an
    /// edge came before it.
    pub fn clock_edge(&mut self) -> bool {
        if let Some(hint) = self.step_hint.take() {
            self.step_samples = hint;
        } else if self.clocked && self.since_edge > 0 {
            self.step_samples = u32::try_from(self.since_edge).unwrap_or(u32::MAX);
        }
        self.since_edge = 0;
        std::mem::replace(&mut self.clocked, true)
    }

    /// Silences the note and drops every grace.
    pub fn silence(&mut self) {
        self.note = None;
        self.gate = Gate::LOW;
        self.drop_graces();
    }

    /// Leaves a held step no note to continue.
    pub fn forget_note(&mut self) {
        self.note = None;
    }

    fn drop_graces(&mut self) {
        self.graces.cancel();
        self.upcoming = None;
        self.chain_started = false;
        self.deferred = None;
    }

    /// Starts a step at a clock edge. Whatever is left of the last one gives
    /// way, a grace chain still sounding included.
    pub fn start_step(&mut self, cue: StepCue) {
        let step = &cue.step;
        // A beat may come a sample before the measured one, where a step is
        // not a whole number of samples: the chain before it has released.
        let released = self.chain_started && self.graces.ends_next();
        let still_high = (cue.counts_silenced_gate && self.gate_was_high)
            || self.gate.is_high()
            || (self.graces.is_active() && !released);
        let chain_on_beat = !step.grace.is_empty() && !self.chain_started;
        self.drop_graces();

        let gate = if cue.bridges {
            Gate::Bridged
        } else {
            Gate::Timed((self.step_samples as f32 * cue.gate_length) as u32)
        };
        self.gate = match step.note {
            Some(note) => {
                self.retrigger_dip = still_high;
                let velocity = step.velocity.unwrap_or(1.0);
                if chain_on_beat {
                    let per_grace = self.per_grace(&step.grace);
                    self.graces
                        .start(step.grace, velocity * self.grace_velocity, per_grace);
                    let chain = GracePlayer::chain_samples(&step.grace, per_grace);
                    self.deferred = Some(Principal {
                        note,
                        velocity,
                        gate: gate.shortened(chain),
                    });
                    Gate::LOW
                } else {
                    self.note = Some(note);
                    self.velocity = velocity;
                    gate
                }
            }
            None if step.held && self.note.is_some() => gate,
            None => {
                self.note = None;
                Gate::LOW
            }
        };

        if let Some(next) = cue.next.filter(|_| !self.grace_on_beat) {
            self.schedule_chain(&next);
        }
    }

    /// Schedules the grace chain of `next`, if it has one, to end as the next
    /// edge is due, and releases this step's note in time for it. A rest has
    /// room for a chain too.
    fn schedule_chain(&mut self, next: &Step) {
        if next.note.is_none() || next.grace.is_empty() {
            return;
        }
        let per_grace = self.per_grace(&next.grace);
        let chain = GracePlayer::chain_samples(&next.grace, per_grace);
        let wait = self.step_samples.saturating_sub(chain);
        if wait == 0 {
            return;
        }
        let upcoming = UpcomingChain {
            chain: next.grace,
            velocity: next.velocity.unwrap_or(1.0) * self.grace_velocity,
            per_grace,
            // Counted down from the edge's own sample.
            starts_in: wait + 1,
        };
        let room = upcoming.room_before();
        self.gate = self.gate.capped(room);
        if let Some(principal) = &mut self.deferred {
            principal.gate = principal.gate.capped(room);
        }
        self.upcoming = Some(upcoming);
    }

    /// Samples each grace of `chain` lasts: the whole chain takes at most
    /// half the step.
    fn per_grace(&self, chain: &GraceChain) -> u32 {
        clamp_per_grace(chain, self.grace_samples, self.step_samples / 2)
    }

    /// Moves on one sample and returns what it sounds. Always inlined: it is
    /// each sequencer's per-sample loop, and a call costs it about a tenth.
    #[inline(always)]
    pub fn next_sample(&mut self) -> Sounding {
        self.advance_graces();
        let grace = self.graces.tick();
        self.since_edge += 1;
        self.gate = match self.gate {
            Gate::Bridged if self.bridge_expired() => Gate::LOW,
            Gate::Bridged => Gate::Bridged,
            Gate::Timed(left) => Gate::Timed(left.saturating_sub(1)),
        };

        let (note, gate, velocity) = match grace {
            Some(grace) => (Some(grace.offset), grace.gate, grace.velocity),
            // The chain has ended before its beat, which came later than
            // measured: its last grace releases until then.
            None if self.chain_started => (self.graces.last_offset(), false, self.velocity),
            None => (self.note, self.gate.is_high(), self.velocity),
        };
        let dip = std::mem::take(&mut self.retrigger_dip);
        let gate = gate && !dip;
        if gate && !self.gate_was_high {
            self.attack_velocity = velocity;
        }
        self.gate_was_high = gate;
        Sounding {
            frequency: note.map_or(0.0, |note| self.frequency(note)),
            gate,
            velocity: self.attack_velocity,
        }
    }

    /// Starts the upcoming chain when it is due, and the deferred principal
    /// once the chain ahead of it has ended.
    #[inline]
    fn advance_graces(&mut self) {
        if let Some(upcoming) = &mut self.upcoming {
            upcoming.starts_in -= 1;
            if upcoming.starts_in == 0 {
                self.graces
                    .start(upcoming.chain, upcoming.velocity, upcoming.per_grace);
                self.upcoming = None;
                self.chain_started = true;
                self.retrigger_dip |= self.gate.is_high();
                self.gate = Gate::LOW;
                // A note its own chain has held back until now has no room
                // left to sound; only a held step could still continue it.
                if let Some(principal) = self.deferred.take() {
                    self.note = Some(principal.note);
                    self.velocity = principal.velocity;
                }
            }
        }
        if self.deferred.is_some() && !self.graces.is_active() {
            if let Some(principal) = self.deferred.take() {
                self.note = Some(principal.note);
                self.velocity = principal.velocity;
                self.gate = match &self.upcoming {
                    Some(upcoming) => principal.gate.capped(upcoming.room_before()),
                    None => principal.gate,
                };
            }
        }
    }

    /// Whether a bridged gate's next clock edge never came (the clock
    /// stopped): two steps after the last one, plus two samples so that a
    /// tempo halving at a fractional step length (an edge up to 2N + 2
    /// samples later) still finds it high. `since_edge` already counts the
    /// sample being played.
    fn bridge_expired(&self) -> bool {
        self.since_edge > 2 * u64::from(self.step_samples) + 2
    }

    fn frequency(&self, offset: i8) -> f32 {
        let note = (i16::from(self.root_note) + i16::from(offset)).clamp(0, 127);
        Note::new(note as u8).frequency()
    }
}
