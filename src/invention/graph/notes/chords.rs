//! The tap of a module that holds several notes on one `gate`: one with a
//! `note_off` output beside it (a `note_player`; see
//! `crate::modules::note_off`).
//!
//! The gate starts each note, and `note_off` ends the ones before the
//! latest, so each is given a voice of its own to be listed on: the lowest
//! one free. A module that never holds more than one plays them all on
//! voice 0, started and ended by its gate, as a sequencer does.

use super::{NoteEdge, TapVoice};
use crate::control_request::GATE_LEVEL;
use crate::modules::divisi::MAX_VOICES;
use crate::modules::note_off::{same_note, NoteOff};

/// The ports such a module plays on, by index, and the notes it holds.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChordTap {
    ports: TapVoice,
    note_off: usize,
    held: Held,
    /// Whether the notes held are yet to be listed: their module counts on
    /// another clock since an edit, so each starts anew on that one.
    unlisted: bool,
}

/// The notes held.
#[derive(Clone, Copy, Debug, Default)]
struct Held {
    /// Per voice, the frequency of the note on it; 0 while it is free.
    notes: [f32; MAX_VOICES],
    /// Per voice, how hard the note on it was struck.
    velocities: [f32; MAX_VOICES],
    /// How many there are.
    count: usize,
    /// The voice of the note struck last.
    latest: usize,
    /// Whether the gate was high on the last sample.
    high: bool,
}

impl ChordTap {
    /// The tap of a module whose `gate` and the ports beside it are `ports`.
    pub(crate) fn new(ports: TapVoice, note_off: usize) -> Self {
        Self {
            ports,
            note_off,
            held: Held::default(),
            unlisted: false,
        }
    }

    /// Holds what `previous`, the same module's tap before an edit, held;
    /// `same_clock` is whether the module still counts on the clock it did.
    pub(super) fn carry_from(&mut self, previous: &Self, same_clock: bool) {
        self.held = previous.held;
        self.unlisted = previous.unlisted || !same_clock;
    }

    /// The voices a note is listed as held on.
    pub(super) fn listed_voices(&self) -> impl Iterator<Item = u16> + '_ {
        self.held.voices().filter(|_| !self.unlisted)
    }

    /// Reads a segment of `frames` samples of the module's outputs, sending
    /// each note's start and end. `edge` makes the edge of a sample, with
    /// what every edge of the module carries.
    pub(super) fn read<'a>(
        &mut self,
        port: impl Fn(usize) -> Option<&'a [f32]>,
        frames: usize,
        edge: impl Fn(usize) -> NoteEdge,
        mut send: impl FnMut(NoteEdge),
    ) {
        let (Some(gate), Some(frequency), Some(note_off)) = (
            port(self.ports.gate),
            port(self.ports.frequency),
            port(self.note_off),
        ) else {
            return;
        };
        let velocity = self.ports.velocity.and_then(&port);
        let held = &mut self.held;
        for i in 0..frames {
            let high = gate[i] >= GATE_LEVEL;
            let struck = high && !held.high;
            held.high = high;
            let anew = std::mem::take(&mut self.unlisted);
            if held.count > 0 {
                let said = NoteOff::read(note_off[i]);
                held.end(said, high && !struck, |voice| {
                    if !anew {
                        send(NoteEdge { voice, ..edge(i) });
                    }
                });
            }
            if anew {
                held.voices().for_each(|voice| {
                    send(held.starting(voice, edge(i)));
                });
            }
            if struck {
                let strength = velocity.map_or(1.0, |velocity| velocity[i]);
                let voice = held.start(frequency[i], strength, |voice| {
                    send(NoteEdge { voice, ..edge(i) });
                });
                send(held.starting(voice, edge(i)));
            }
        }
    }
}

impl Held {
    /// The voices a note is on.
    fn voices(&self) -> impl Iterator<Item = u16> + '_ {
        let notes = self.notes.iter().enumerate();
        notes
            .filter(|(_, &note)| note != 0.0)
            .map(|(v, _)| v as u16)
    }

    /// The start of the note on `voice`, at `edge`.
    fn starting(&self, voice: u16, edge: NoteEdge) -> NoteEdge {
        NoteEdge {
            voice,
            on: true,
            frequency: self.notes[voice as usize],
            velocity: self.velocities[voice as usize],
            ..edge
        }
    }

    /// Frees the voices of the notes that `said` ends, telling `ended` each;
    /// `holds` is whether the gate holds the latest.
    #[inline]
    fn end(&mut self, said: NoteOff, holds: bool, mut ended: impl FnMut(u16)) {
        if said == NoteOff::EarlierToo {
            return;
        }
        for (v, note) in self.notes.iter_mut().enumerate() {
            let over = match said {
                NoteOff::Ends(pitch) => same_note(pitch, *note),
                _ => !(holds && v == self.latest),
            };
            if *note != 0.0 && over {
                *note = 0.0;
                self.count -= 1;
                ended(v as u16);
            }
        }
    }

    /// Puts a note at `frequency`, struck as hard as `velocity`, on the
    /// lowest free voice, or with none free on the latest note's, which
    /// `ended` is then told. Returns it.
    fn start(&mut self, frequency: f32, velocity: f32, mut ended: impl FnMut(u16)) -> u16 {
        let free = self.notes.iter().position(|&note| note == 0.0);
        let v = free.unwrap_or_else(|| {
            ended(self.latest as u16);
            self.count -= 1;
            self.latest
        });
        // Held whatever its pitch says: 0 marks a voice as free.
        self.notes[v] = if frequency == 0.0 {
            f32::NAN
        } else {
            frequency
        };
        self.velocities[v] = velocity;
        self.count += 1;
        self.latest = v;
        v as u16
    }
}
