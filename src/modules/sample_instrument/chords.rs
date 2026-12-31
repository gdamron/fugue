//! How a sample instrument whose `note_off` is wired ends notes.
//!
//! The gate then only strikes them: each ends as `note_off` names it (see
//! `crate::modules::note_off`), so the pool holds a chord. Voices are given
//! out as ever (see `notes`), a note whose key is up before one whose key is
//! down. A note the `note_on` control struck is not the gate's: it ends when
//! `note_off`, input or control, names it.
//!
//! As the wire goes away, notes the gate does not hold end.

use super::{SampleInstrument, NOTE_OFF_IN};
use crate::modules::note_off::NoteOff;
use crate::modules::sample_instrument::voice::note_from_freq;

/// What the instrument keeps to end each note by itself.
#[derive(Default)]
pub(super) struct Chords {
    /// Whether, on the last frame, notes before the latest could be held.
    pub(super) on: bool,
    /// The voice of the latest note the gate struck, by its ordinal.
    latest: Option<u64>,
}

impl SampleInstrument {
    /// Notes that the gate struck a note, on the voice in `slot` if it plays.
    pub(super) fn gate_struck(&mut self, slot: Option<usize>) {
        self.chords.latest = slot.map(|slot| {
            self.voices[slot].by_gate = true;
            self.voices[slot].started
        });
    }

    /// Ends the notes that are over by what `note_off` says on frame `i`:
    /// `holds` is whether the gate holds the latest note. Returns whether
    /// that settles it; if not, the gate's fall ends the latest.
    pub(super) fn end_as_said(
        &mut self,
        i: usize,
        holds: bool,
        release: (f32, bool),
        pedal: bool,
    ) -> bool {
        let said = NoteOff::read(self.inputs.at(NOTE_OFF_IN, i));
        let before = self.chords.on;
        self.chords.on = matches!(said, NoteOff::Ends(_) | NoteOff::EarlierToo);
        match said {
            NoteOff::EarlierToo => true,
            NoteOff::Ends(pitch) => {
                self.note_off(note_from_freq(pitch), release, false, pedal);
                true
            }
            NoteOff::LatestOnly | NoteOff::Unsaid if before => {
                let latest = self.chords.latest.filter(|_| holds);
                for voice in self.voices.iter_mut() {
                    if voice.by_gate && voice.key_down() && latest != Some(voice.started) {
                        voice.key_up(pedal, release.0, release.1);
                        self.pedal_holds |= pedal;
                    }
                }
                true
            }
            NoteOff::LatestOnly | NoteOff::Unsaid => false,
        }
    }
}
