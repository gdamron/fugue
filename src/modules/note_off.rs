//! `note_off`: the signal that ends each held note by itself, so a chord can
//! be held through one line of `frequency`, `gate` and `velocity`.
//!
//! The gate alone says that the latest note is held. A source that holds
//! several (`note_player`) says the rest on `note_off`, wired beside the
//! gate to what gives notes out to voices (`divisi`, `sample_instrument`):
//!
//! - a frequency above 0, for one sample: the note of that pitch ends;
//! - [`LATEST_ONLY`]: no note is held but the latest, while the gate is high;
//! - [`EARLIER_TOO`]: notes struck before the latest are held as well, and
//!   the gate's fall ends nothing.
//!
//! An input nothing is wired to reads 0, which leaves every end to the gate.
//! A constant other than 0 is needed for that: inside a development an
//! exposed input counts as wired whether or not the piece wires it.
//!
//! The two constants make a held note's end certain. A source that is
//! replaced while a chord is held never says that those notes ended, but it
//! starts with nothing held, and says so. Cables to one input add up, and two
//! sources add up to no more than the latest held: a chord may end early
//! there, and no note is left sounding.

/// No note is held but the latest, while the gate is high.
pub(crate) const LATEST_ONLY: f32 = -2.0;
/// Notes struck before the latest are held as well.
pub(crate) const EARLIER_TOO: f32 = -1.0;

/// One cent as a frequency ratio (2^(1/1200)): two pitches within it of each
/// other are the same note.
const CENT: f32 = 1.000_577_8;

/// Whether two frequencies are the same note, within a cent. A frequency of
/// zero or less, or one that is not a number, is no note.
#[inline]
pub(crate) fn same_note(a: f32, b: f32) -> bool {
    a > 0.0 && b > 0.0 && a <= b * CENT && b <= a * CENT
}

/// What `note_off` says on one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NoteOff {
    /// Nothing: the gate says when a note ends.
    Unsaid,
    /// The note of this frequency ends.
    Ends(f32),
    /// Only the latest note is held, while the gate is high.
    LatestOnly,
    /// Notes before the latest are held as well.
    EarlierToo,
}

impl NoteOff {
    /// Reads one sample. An input gliding to or from 0 as a connection is
    /// edited passes through `EarlierToo`, which ends nothing until it is there.
    #[inline]
    pub(crate) fn read(sample: f32) -> Self {
        if sample > 0.0 {
            Self::Ends(sample)
        } else if sample <= (LATEST_ONLY + EARLIER_TOO) / 2.0 {
            Self::LatestOnly
        } else if sample < 0.0 {
            Self::EarlierToo
        } else {
            // 0, or not a number.
            Self::Unsaid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_reads_as_what_it_says_of_the_notes_held() {
        for (sample, said) in [
            (0.0, NoteOff::Unsaid),
            (-0.0, NoteOff::Unsaid),
            (f32::NAN, NoteOff::Unsaid),
            (440.0, NoteOff::Ends(440.0)),
            (LATEST_ONLY, NoteOff::LatestOnly),
            (EARLIER_TOO, NoteOff::EarlierToo),
            (-0.01, NoteOff::EarlierToo),
        ] {
            assert_eq!(NoteOff::read(sample), said, "{sample}");
        }
    }

    #[test]
    fn two_sources_on_one_input_leave_no_earlier_note_held() {
        for one in [LATEST_ONLY, EARLIER_TOO] {
            for other in [LATEST_ONLY, EARLIER_TOO] {
                assert_eq!(NoteOff::read(one + other), NoteOff::LatestOnly);
            }
        }
    }

    #[test]
    fn a_cent_apart_is_the_same_note_and_silence_is_none() {
        assert!(same_note(440.0, 440.0));
        assert!(same_note(440.0, 440.2) && same_note(440.2, 440.0));
        assert!(!same_note(440.0, 466.16) && !same_note(466.16, 440.0));
        for none in [0.0, -1.0, f32::NAN] {
            assert!(!same_note(none, none), "{none}");
        }
    }
}
