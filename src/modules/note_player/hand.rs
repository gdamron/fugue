//! The hand on the keys: up to so many notes at once, each press played in
//! the order it came, without allocating.
//!
//! Presses sent together land on one sample, so they wait their turn here:
//! two samples each while there is room. Each note sounds for [`SHORTEST`] at
//! least, so a key let go on the sample it was pressed is heard, and the gate
//! is low for a sample before a strike, which is what makes an instrument
//! strike it. With no room left the note held longest gives way, unless one
//! is about to end anyway.
//!
//! The gate says whether the note struck last is held. What it cannot say of
//! the notes before it, `note_off` does (see `crate::modules::note_off`): one
//! ends on a sample at most, so each can be named. A hand of one note never
//! needs to name any.

use std::collections::VecDeque;

use super::controls::Press;
use crate::modules::note_off::{EARLIER_TOO, LATEST_ONLY};

/// The shortest a note sounds, in seconds: four taps sent at once are over
/// well within 50 ms.
const SHORTEST: f32 = 0.01;

/// How long a note sounds past its press, or past the last word that its key
/// is still down, in seconds. Whoever holds a key says so every second or
/// so; once nobody does, the note ends.
const LEASE: f32 = 4.0;

/// The softest a note is struck: the softest press a MIDI keyboard can send.
/// Every press is heard, and a velocity near 0 plays nothing on some
/// instruments, while others take 0 itself for one nobody wired, and play it
/// at full strength.
const SOFTEST: f32 = 1.0 / 127.0;

/// The most presses that wait their turn: past any hand, or two.
pub(super) const WAITING: usize = 64;

/// A press waiting its turn.
struct Waiting {
    note: u8,
    velocity: f32,
    /// Its key has already come up.
    released: bool,
}

/// A note held.
struct Held {
    note: u8,
    released: bool,
    /// Samples it must sound for yet.
    owed: u32,
    /// Samples until it ends by itself.
    lease: u32,
}

impl Held {
    /// Whether its key is up, or taken to be.
    fn let_go(&self) -> bool {
        self.released || self.lease == 0
    }
}

/// What is played on one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Played {
    /// In Hz: the latest note's, kept as it rings out, so its tail never
    /// bends; 0 before the first.
    pub(super) frequency: f32,
    /// Whether the latest note is held.
    pub(super) gate: bool,
    /// How hard the latest note was struck; it changes only as the gate
    /// rises.
    pub(super) velocity: f32,
    /// What there is to say of the notes before it.
    pub(super) note_off: f32,
}

pub(super) struct Hand {
    shortest: u32,
    lease: u32,
    /// The most notes held at once.
    most: usize,
    /// Room for [`WAITING`] is made as it is built, and never outgrown.
    waiting: VecDeque<Waiting>,
    /// The notes held, in the order struck. Room for `most` is made as it is
    /// built, and never outgrown.
    held: Vec<Held>,
    /// Whether the last of them is the note struck last.
    latest: bool,
    played: Played,
}

impl Hand {
    pub(super) fn new(sample_rate: u32, most: usize) -> Self {
        // Its notes' frequencies are read on the audio thread.
        crate::music::force_frequencies();
        let samples = |seconds: f32| (seconds * sample_rate as f32).round() as u32;
        let most = most.max(1);
        Self {
            shortest: samples(SHORTEST).max(1),
            lease: samples(LEASE),
            most,
            waiting: VecDeque::with_capacity(WAITING),
            held: Vec::with_capacity(most),
            latest: false,
            played: Played {
                frequency: 0.0,
                gate: false,
                velocity: 1.0,
                note_off: LATEST_ONLY,
            },
        }
    }

    pub(super) fn played(&self) -> Played {
        self.played
    }

    /// Whether nothing sounds and nothing waits.
    pub(super) fn idle(&self) -> bool {
        self.held.is_empty() && self.waiting.is_empty()
    }

    /// Presses a key, to sound as soon as those before it have; `velocity`
    /// is how hard, for a press that does not say. Returns whether there was
    /// room.
    pub(super) fn press(&mut self, press: Press, velocity: f32) -> bool {
        let room = self.waiting.len() < WAITING;
        if room {
            self.waiting.push_back(Waiting {
                note: press.note,
                velocity: press.strength.unwrap_or(velocity).max(SOFTEST),
                released: false,
            });
        }
        room
    }

    /// Lets the key of `note` go: its last press, whether it sounds yet or
    /// waits. One that has given way holds nothing.
    pub(super) fn release(&mut self, note: u8) {
        if let Some(last) = (self.waiting.iter_mut()).rfind(|press| press.note == note) {
            last.released = true;
        } else if let Some(held) = self.held.iter_mut().find(|held| held.note == note) {
            held.released = true;
        }
    }

    /// Takes word that the key of `note` is still down. One still waiting
    /// its turn has all its time to come.
    pub(super) fn hold(&mut self, note: u8) {
        if let Some(held) = self.held.iter_mut().find(|held| held.note == note) {
            held.lease = self.lease;
        }
    }

    /// Plays one sample.
    #[inline]
    pub(super) fn play(&mut self) -> Played {
        let ended = self.end_one();
        // The next press strikes once there is room and the gate has been low.
        let strikes = self.next_has_room();
        if strikes && !self.played.gate {
            if let Some(next) = self.waiting.pop_front() {
                self.strike(next);
            }
            self.played.gate = true;
        } else {
            self.played.gate = self.latest && !strikes;
        }
        for held in &mut self.held {
            held.owed = held.owed.saturating_sub(1);
            held.lease = held.lease.saturating_sub(1);
        }
        let earlier = self.held.len() > usize::from(self.played.gate);
        self.played.note_off = match ended {
            _ if !earlier => LATEST_ONLY,
            Some(note) => frequency(note),
            None => EARLIER_TOO,
        };
        self.played
    }

    /// Ends one note that is over, if any: one let go, one struck again, or
    /// with no room for the next the one held longest. Returns the note.
    #[inline]
    fn end_one(&mut self) -> Option<u8> {
        let next = self.waiting.front().map(|press| press.note);
        let full = next.is_some() && self.held.len() == self.most;
        let goes = |held: &Held| held.let_go() || next == Some(held.note);
        let mut over = (self.held.iter()).position(|held| held.owed == 0 && goes(held));
        if over.is_none() && full && !self.held.iter().any(goes) {
            over = (self.held[0].owed == 0).then_some(0);
        }
        let over = over?;
        self.latest &= over + 1 < self.held.len();
        Some(self.held.remove(over).note)
    }

    /// Whether a press waits that nothing held is in the way of.
    fn next_has_room(&self) -> bool {
        (self.waiting.front()).is_some_and(|next| {
            self.held.len() < self.most && self.held.iter().all(|held| held.note != next.note)
        })
    }

    fn strike(&mut self, next: Waiting) {
        self.played.frequency = frequency(next.note);
        self.played.velocity = next.velocity;
        self.latest = true;
        self.held.push(Held {
            note: next.note,
            released: next.released,
            owed: self.shortest,
            lease: self.lease,
        });
    }
}

fn frequency(note: u8) -> f32 {
    crate::music::Note::new(note).frequency()
}
