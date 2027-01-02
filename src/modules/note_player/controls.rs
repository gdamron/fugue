//! The note player's declared controls, and how a press is read.
//!
//! `note_on`, `note_off` and `note_hold` are events, each read on a control
//! thread, so a note or a strength out of range is refused with its reason
//! before anything reaches the audio thread. A press carries its note and
//! its strength in one value: were the strength a control of its own, two
//! presses landing on one sample would share the last strength written.

use crate::control_request::{
    index_of, ControlContext, ControlDecl, ControlIndex, ControlTable, DeclKind, RtValue,
    ValueReader,
};
use crate::ControlValue;

pub(super) const NOTE_ON: ControlIndex = index_of(DECLS, "note_on");
pub(super) const NOTE_OFF: ControlIndex = index_of(DECLS, "note_off");
pub(super) const NOTE_HOLD: ControlIndex = index_of(DECLS, "note_hold");
pub(super) const VELOCITY: ControlIndex = index_of(DECLS, "velocity");

/// How hard a press that names no strength plays, until `velocity` is set.
pub(super) const DEFAULT_VELOCITY: f32 = 0.8;

const HIGHEST_NOTE: i32 = 127;

const DECLS: &[ControlDecl] = &[
    ControlDecl::new(
        "note_on",
        DeclKind::Integer {
            min: 0,
            max: Press::HIGHEST,
        },
        RtValue::I32(0),
        "Press a key: a note from 0 to 127 ('60' is middle C), then how hard from 0 to 1 \
         if not as hard as velocity says ('60 0.3'). It ends the note before it, unless \
         voice_count lets that one be held too. Dropped during a pause unless timed",
    )
    .event()
    .only_while_playing()
    .read_by(ValueReader { read: read_press }),
    ControlDecl::new(
        "note_off",
        DeclKind::Integer {
            min: 0,
            max: HIGHEST_NOTE,
        },
        RtValue::I32(0),
        "Let a key go: its note, from 0 to 127. A key whose note has given way to a later \
         one changes nothing",
    )
    .event()
    .reserved()
    .read_by(ValueReader { read: read_note }),
    ControlDecl::new(
        "note_hold",
        DeclKind::Integer {
            min: 0,
            max: HIGHEST_NOTE,
        },
        RtValue::I32(0),
        "Say a key is still down: its note, from 0 to 127. A note ends by itself 4 seconds \
         after its press or the last of these, so send one every second or so",
    )
    .event()
    .read_by(ValueReader { read: read_note }),
    ControlDecl::new(
        "velocity",
        DeclKind::Number { min: 0.0, max: 1.0 },
        RtValue::F32(DEFAULT_VELOCITY),
        "How hard a press that names no strength plays",
    )
    .clamped(0.0, 1.0),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);

/// A key pressed: its note, and how hard, if the press says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Press {
    pub(super) note: u8,
    pub(super) strength: Option<f32>,
}

impl Press {
    /// Strengths are kept to a ten-thousandth, as finely as a note's is
    /// listed.
    const STEPS: i32 = 10_000;
    /// The step that stands for no strength.
    const UNSAID: i32 = Self::STEPS + 1;
    const PER_NOTE: i32 = Self::STEPS + 2;
    const HIGHEST: i32 = (HIGHEST_NOTE + 1) * Self::PER_NOTE - 1;

    /// The press as the one number that carries it to the audio thread.
    fn packed(self) -> i32 {
        let step = self.strength.map_or(Self::UNSAID, |strength| {
            (strength * Self::STEPS as f32).round() as i32
        });
        i32::from(self.note) * Self::PER_NOTE + step
    }

    /// The press `packed` carries, or `None` when it carries none.
    pub(super) fn unpacked(packed: i32) -> Option<Self> {
        if !(0..=Self::HIGHEST).contains(&packed) {
            return None;
        }
        let step = packed % Self::PER_NOTE;
        Some(Self {
            note: (packed / Self::PER_NOTE) as u8,
            strength: (step != Self::UNSAID).then_some(step as f32 / Self::STEPS as f32),
        })
    }
}

fn read_press(_: &ControlContext<'_>, value: &ControlValue) -> Result<RtValue, String> {
    let press = match value {
        ControlValue::Number(note) => Press {
            note: in_range(*note)?,
            strength: None,
        },
        ControlValue::String(text) => {
            let mut words = text.split_whitespace();
            let (note, strength) = (words.next(), words.next());
            if words.next().is_some() {
                return Err(format!("{PRESS_EXPECTED}, not '{text}'"));
            }
            Press {
                note: spelled(note.unwrap_or_default())?,
                strength: strength.map(strength_in_range).transpose()?,
            }
        }
        ControlValue::Bool(value) => return Err(format!("{PRESS_EXPECTED}, not {value}")),
    };
    Ok(RtValue::I32(press.packed()))
}

const PRESS_EXPECTED: &str =
    "A press is a note from 0 to 127, then a strength from 0 to 1 if it names one ('60 0.3')";

fn read_note(_: &ControlContext<'_>, value: &ControlValue) -> Result<RtValue, String> {
    let note = match value {
        ControlValue::Number(note) => in_range(*note),
        ControlValue::String(text) => spelled(text.trim()),
        ControlValue::Bool(value) => Err(note_expected(value)),
    };
    note.map(|note| RtValue::I32(note.into()))
}

fn spelled(word: &str) -> Result<u8, String> {
    let number: f32 = word
        .parse()
        .map_err(|_| note_expected(format_args!("'{word}'")))?;
    in_range(number)
}

/// The note `number` names, rounded to a whole one; its range is held to
/// before it is rounded, so 127.4 names none.
fn in_range(number: f32) -> Result<u8, String> {
    match (0.0..=HIGHEST_NOTE as f32).contains(&number) {
        true => Ok(number.round() as u8),
        false => Err(note_expected(number)),
    }
}

fn note_expected(got: impl std::fmt::Display) -> String {
    format!("A note is a number from 0 to 127 (60 is middle C), not {got}")
}

fn strength_in_range(word: &str) -> Result<f32, String> {
    let strength = word.parse().ok();
    strength
        .filter(|strength| (0.0..=1.0).contains(strength))
        .ok_or_else(|| format!("A strength is a number from 0 to 1, not {word}"))
}
