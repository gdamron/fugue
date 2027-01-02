//! How a `divisi` whose `note_off` is wired ends notes, and gives them out.
//!
//! The gate then only starts notes: each ends as `note_off` names it (see
//! `crate::modules::note_off`), and the voices of the others are not
//! touched. With a note given out as below, a held one gives way only when
//! every voice holds one: the one struck longest ago then does. The gate's
//! low sample between two strikes ends nothing.
//!
//! A new note takes, in this order:
//!
//! - with `reuse_pitch`, the voice last given its pitch;
//! - of the voices holding no note, the one that has rung out the longest,
//!   voices never struck first in index order;
//! - the held note struck longest ago.
//!
//! As the wire goes away, notes the gate does not hold end.

use super::{Divisi, GATE_IN, MAX_VOICES, NOTE_OFF_IN};
use crate::modules::note_off::{same_note, NoteOff};
use crate::modules::ports::rises;

/// What a `divisi` keeps to end each note by itself.
#[derive(Clone, Copy, Default)]
pub(super) struct Chords {
    /// Whether `note_off` said anything on the last frame.
    pub(super) on: bool,
    /// Whether it did as the block began.
    was_on: bool,
    /// The gate input on the frame before the block.
    gate_before: f32,
    /// Per voice, how many strikes there had been as its note ended.
    ended_at: [u64; MAX_VOICES],
}

impl Chords {
    /// Before a block whose gate comes from `gate`.
    pub(super) fn begin(&mut self, gate: f32) {
        self.was_on = self.on;
        self.gate_before = gate;
    }
}

impl Divisi {
    /// Ends the notes that are over by what `note_off` says on frame `i` of
    /// `frames`: `holds` is whether the gate holds the latest note. Returns
    /// the voices they were on, by bit.
    pub(super) fn end_as_said(
        &mut self,
        said: NoteOff,
        holds: bool,
        i: usize,
        frames: usize,
    ) -> u16 {
        self.chords.on = said != NoteOff::Unsaid;
        let held = (0..self.voices).filter(|&v| self.gate_state[v] > 0.5);
        let over = match said {
            NoteOff::EarlierToo => 0,
            NoteOff::Ends(pitch) => held
                .filter(|&v| same_note(pitch, self.latched_frequency[v]))
                .min_by_key(|&v| self.struck_at[v])
                .map_or(0, |v| 1 << v),
            NoteOff::LatestOnly | NoteOff::Unsaid => held
                .filter(|&v| !holds || v != self.active)
                .fold(0, |over, v| over | 1 << v),
        };
        if over != 0 {
            for v in (0..self.voices).filter(|&v| over & (1 << v) != 0) {
                let gate = self.gate_index(v);
                self.outputs[gate][i..frames].fill(0.0);
                self.gate_state[v] = 0.0;
                self.chords.ended_at[v] = self.strikes;
            }
        }
        over
    }

    /// The voice for a note at `frequency` (see the module docs), counting
    /// the strike.
    pub(super) fn claim_free(&mut self, frequency: f32) -> usize {
        let voices = 0..self.voices;
        let again = voices
            .clone()
            .filter(|&v| self.reuse_pitch && self.struck_at[v] != 0)
            .filter(|&v| same_note(frequency, self.latched_frequency[v]))
            .max_by_key(|&v| self.struck_at[v]);
        let v = again
            .or_else(|| {
                let free = voices.clone().filter(|&v| self.gate_state[v] <= 0.5);
                free.min_by_key(|&v| match self.struck_at[v] {
                    0 => (0, 0),
                    struck => (self.chords.ended_at[v].max(1), struck),
                })
            })
            .or_else(|| voices.min_by_key(|&v| self.struck_at[v]))
            .unwrap_or(0);
        self.strikes += 1;
        self.struck_at[v] = self.strikes;
        // Where a note goes next should `note_off` be unwired.
        self.cursor = (v + 1) % self.voices;
        v
    }

    /// Takes over how `previous`'s first `kept` voices ended their notes.
    pub(super) fn carry_chords_from(&mut self, previous: &Divisi, kept: usize) {
        self.chords = Chords {
            ended_at: [0; MAX_VOICES],
            ..previous.chords
        };
        self.chords.ended_at[..kept].copy_from_slice(&previous.chords.ended_at[..kept]);
    }

    /// Whether `note_off` said anything as the last block began or ended.
    pub(crate) fn ends_by_note(&self) -> bool {
        self.chords.on || self.chords.was_on
    }

    /// The frame of the last block, `frames` long, on which `note_off` ended
    /// the note at `frequency` held on a voice that left the pool in a
    /// carry. `latest` is whether no note has been struck since it, and is
    /// kept up.
    pub(crate) fn left_ended(
        &self,
        frequency: f32,
        latest: &mut bool,
        frames: usize,
    ) -> Option<usize> {
        let mut last = self.chords.gate_before;
        (0..frames).find(|&i| {
            let gate = self.inputs.at(GATE_IN, i);
            *latest &= !rises(gate, last);
            last = gate;
            match NoteOff::read(self.inputs.at(NOTE_OFF_IN, i)) {
                NoteOff::EarlierToo => false,
                NoteOff::Ends(pitch) => same_note(pitch, frequency),
                NoteOff::LatestOnly | NoteOff::Unsaid => !(*latest && gate > 0.5),
            }
        })
    }
}
