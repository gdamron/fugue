//! A pitch as a MIDI note number, from a spelling or a frequency.

use crate::lookup_tables::{Lookup, Table};

/// Precomputed Hz for every MIDI note 0..=127.
///
/// `Note::frequency` does ~600k calls/sec across a 13-voice piece on the audio
/// thread; the table replaces a `powf` per call with a single array load.
pub(crate) static MIDI_FREQUENCIES: Table<MidiFrequencies> = Table::new();

/// Builds the table now, where a module that reads it is made, so its
/// `process()` never builds it on the audio thread.
pub(crate) fn force_frequencies() {
    MIDI_FREQUENCIES.get();
}

/// Hz for every MIDI note 0..=127.
pub(crate) struct MidiFrequencies([f32; 128]);

impl Lookup for MidiFrequencies {
    fn len() -> usize {
        128
    }

    fn write_part(_index: usize, out: &mut Vec<f32>) {
        out.extend((0..128).map(|i| 440.0 * 2.0_f32.powf((i as f32 - 69.0) / 12.0)));
    }

    fn from_values(values: Vec<f32>) -> Self {
        Self(values.try_into().unwrap())
    }

    #[cfg(test)]
    fn to_values(&self) -> Vec<f32> {
        self.0.to_vec()
    }
}

/// A musical note represented as a MIDI note number.
///
/// MIDI note numbers range from 0-127, where 60 is middle C (C4)
/// and 69 is A4 (440 Hz).
#[derive(Debug, Clone, Copy)]
pub struct Note {
    /// The MIDI note number (0-127).
    pub midi_note: u8,
}

impl Note {
    /// Creates a note from a MIDI note number.
    pub fn new(midi_note: u8) -> Self {
        Self { midi_note }
    }

    /// Returns the frequency of this note in Hz.
    ///
    /// Uses A4 (note 69) = 440 Hz as the reference. Backed by a precomputed
    /// 128-entry table so the audio thread does not pay a `powf` per sample.
    pub fn frequency(&self) -> f32 {
        MIDI_FREQUENCIES.get().0[self.midi_note.min(127) as usize]
    }

    /// Creates a note from a frequency in Hz.
    ///
    /// The frequency is rounded to the nearest MIDI note, from 0 to 127.
    pub fn from_frequency(freq: f32) -> Self {
        let midi = 69.0 + 12.0 * (freq / 440.0).log2();
        Self {
            midi_note: midi.round().clamp(0.0, 127.0) as u8,
        }
    }

    /// Creates a note from a spelled pitch: step letter, chromatic alteration
    /// (sharps positive, flats negative), and scientific octave — the spelling
    /// used by notation formats like MusicXML (`Eb4` = step 'E', alter -1,
    /// octave 4 = MIDI 63).
    ///
    /// Returns `None` for an invalid step letter or a pitch outside MIDI
    /// 0..=127.
    pub fn from_spelling(step: char, alter: i32, octave: i32) -> Option<Self> {
        let semitone = step_semitone(step)? as i32;
        let midi = (octave + 1) * 12 + semitone + alter;
        u8::try_from(midi).ok().filter(|&m| m <= 127).map(Self::new)
    }
}

/// Semitone offset of a step letter within the octave (C = 0 … B = 11), or
/// `None` if the letter is not a pitch step.
pub fn step_semitone(step: char) -> Option<u8> {
    match step.to_ascii_uppercase() {
        'C' => Some(0),
        'D' => Some(2),
        'E' => Some(4),
        'F' => Some(5),
        'G' => Some(7),
        'A' => Some(9),
        'B' => Some(11),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_and_its_frequency_convert_both_ways() {
        assert_eq!(Note::new(69).frequency(), 440.0);
        for midi in 0..=127 {
            let note = Note::from_frequency(Note::new(midi).frequency());
            assert_eq!(note.midi_note, midi);
        }
        // Rounded to the nearest note: 450 Hz is 39 cents over A4.
        assert_eq!(Note::from_frequency(450.0).midi_note, 69);
    }

    #[test]
    fn a_frequency_past_the_midi_range_is_its_first_or_last_note() {
        assert_eq!(Note::from_frequency(20_000.0).midi_note, 127);
        assert_eq!(Note::from_frequency(1.0).midi_note, 0);
        assert_eq!(Note::from_frequency(0.0).midi_note, 0);
        assert_eq!(Note::new(200).frequency(), Note::new(127).frequency());
    }

    #[test]
    fn spells_pitches_to_midi() {
        assert_eq!(Note::from_spelling('C', 0, 4).unwrap().midi_note, 60);
        assert_eq!(Note::from_spelling('E', -1, 4).unwrap().midi_note, 63);
        assert_eq!(Note::from_spelling('F', 1, 5).unwrap().midi_note, 78);
        assert_eq!(Note::from_spelling('A', 0, 0).unwrap().midi_note, 21);
        // Enharmonic spellings land on the same key.
        assert_eq!(
            Note::from_spelling('B', 1, 3).unwrap().midi_note,
            Note::from_spelling('C', 0, 4).unwrap().midi_note
        );
    }

    #[test]
    fn rejects_bad_letters_and_out_of_range_pitches() {
        assert!(Note::from_spelling('H', 0, 4).is_none());
        assert!(Note::from_spelling('C', -1, -1).is_none()); // below MIDI 0
        assert!(Note::from_spelling('G', 1, 9).is_none()); // above MIDI 127
        assert_eq!(step_semitone('g'), Some(7));
        assert_eq!(step_semitone('x'), None);
    }
}
