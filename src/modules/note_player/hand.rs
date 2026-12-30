//! The hand on the keys: one note at a time, each press played in the order
//! it came, without allocating.
//!
//! Presses sent together land on one sample, so they wait their turn here.
//! Each note sounds for [`SHORTEST`] at least, so a key let go on the sample
//! it was pressed is heard, and the gate is low for a sample between two
//! notes, which is what makes an instrument strike the second.

use std::collections::VecDeque;

use super::controls::Press;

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

/// The note sounding.
struct Sounding {
    note: u8,
    released: bool,
    /// Samples it must sound for yet.
    owed: u32,
    /// Samples until it ends by itself.
    lease: u32,
}

/// What is played on one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Played {
    /// In Hz: the latest note's, kept as it rings out, so its tail never
    /// bends; 0 before the first.
    pub(super) frequency: f32,
    pub(super) gate: bool,
    /// How hard the latest note was struck; it changes only as the gate
    /// rises.
    pub(super) velocity: f32,
}

pub(super) struct Hand {
    shortest: u32,
    lease: u32,
    /// Room for [`WAITING`] is made as it is built, and never outgrown.
    waiting: VecDeque<Waiting>,
    sounding: Option<Sounding>,
    played: Played,
}

impl Hand {
    pub(super) fn new(sample_rate: u32) -> Self {
        // Its notes' frequencies are read on the audio thread.
        crate::music::force_frequencies();
        let samples = |seconds: f32| (seconds * sample_rate as f32).round() as u32;
        Self {
            shortest: samples(SHORTEST).max(1),
            lease: samples(LEASE),
            waiting: VecDeque::with_capacity(WAITING),
            sounding: None,
            played: Played {
                frequency: 0.0,
                gate: false,
                velocity: 1.0,
            },
        }
    }

    pub(super) fn played(&self) -> Played {
        self.played
    }

    /// Whether nothing sounds and nothing waits.
    pub(super) fn idle(&self) -> bool {
        self.sounding.is_none() && self.waiting.is_empty()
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

    /// Lets the key of `note` go. Only the key pressed last can be holding
    /// anything: any before it has given way.
    pub(super) fn release(&mut self, note: u8) {
        if let Some(last) = self.waiting.back_mut() {
            last.released |= last.note == note;
        } else if let Some(sounding) = &mut self.sounding {
            sounding.released |= sounding.note == note;
        }
    }

    /// Takes word that the key of `note` is still down. One still waiting
    /// its turn has all its time to come, and ends the note before it held
    /// or not.
    pub(super) fn hold(&mut self, note: u8) {
        if let Some(sounding) = self.sounding.as_mut().filter(|s| s.note == note) {
            sounding.lease = self.lease;
        }
    }

    /// Plays one sample.
    #[inline]
    pub(super) fn play(&mut self) -> Played {
        if let Some(sounding) = &self.sounding {
            let over = sounding.released || sounding.lease == 0 || !self.waiting.is_empty();
            if over && sounding.owed == 0 {
                self.sounding = None;
            }
        }
        if self.sounding.is_none() && !self.played.gate {
            if let Some(next) = self.waiting.pop_front() {
                self.start(next);
            }
        }
        if let Some(sounding) = &mut self.sounding {
            sounding.owed = sounding.owed.saturating_sub(1);
            sounding.lease = sounding.lease.saturating_sub(1);
        }
        self.played.gate = self.sounding.is_some();
        self.played
    }

    fn start(&mut self, next: Waiting) {
        self.played.frequency = crate::music::Note::new(next.note).frequency();
        self.played.velocity = next.velocity;
        self.sounding = Some(Sounding {
            note: next.note,
            released: next.released,
            owed: self.shortest,
            lease: self.lease,
        });
    }
}
