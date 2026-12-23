//! The melody's controls, all declared: its scalars, one degree and one
//! weight per scale position, and the whole scale and whole weights as
//! payloads built on a control thread. Every one changes only as the audio
//! thread applies a request, so a write never waits and never races
//! another: they land one at a time, in order.

use serde_json::Value;

use crate::control_request::{
    index_of, ControlContext, ControlDecl, ControlIndex, ControlTable, DeclKind, PayloadCodec,
    Prepared, RtValue,
};
use crate::module_config::{finite_f32, whole_number};
use crate::modules::seeded_stream::seed_decl;
use crate::payload::Payload;
use crate::ControlValue;

/// Maximum number of scale positions a melody can choose between.
pub(crate) const MAX_DEGREES: usize = 128;

pub(super) const ROOT_NOTE: ControlIndex = index_of(DECLS, "root_note");
pub(super) const DEGREE_COUNT: ControlIndex = index_of(DECLS, "degree_count");
pub(super) const SEED: ControlIndex = index_of(DECLS, "seed");
pub(super) const DEGREES: ControlIndex = index_of(DECLS, "degrees");
pub(super) const NOTE_WEIGHTS: ControlIndex = index_of(DECLS, "note_weights");
const FIRST_DEGREE: u16 = index_of(DECLS, "degree").0;
const FIRST_WEIGHT: u16 = index_of(DECLS, "note_weight").0;

const DECLS: &[ControlDecl] = &[
    ControlDecl::new(
        "root_note",
        DeclKind::Number {
            min: 0.0,
            max: 127.0,
        },
        RtValue::F32(60.0),
        "Root MIDI note number",
    )
    .clamped(0.0, 127.0)
    .whole()
    .note(),
    ControlDecl::new(
        "degree_count",
        DeclKind::Number {
            min: 1.0,
            max: MAX_DEGREES as f32,
        },
        RtValue::F32(7.0),
        "Number of active scale degrees",
    )
    .clamped(1.0, MAX_DEGREES as f32)
    .whole(),
    seed_decl(
        "RNG seed: same seed, same melody; setting it (re)starts the stream. \
         -1 is no seed (entropy), as with none configured. Controls hold 24 \
         bits of integer: set a full 64-bit seed in config.",
    ),
    ControlDecl::payload(
        "degrees",
        PayloadCodec {
            prepare: prepare_degrees,
        },
        "The scale as a JSON array of degrees: sets the count to its length \
         and forgets degrees written to single positions",
    ),
    ControlDecl::payload(
        "note_weights",
        PayloadCodec {
            prepare: prepare_weights,
        },
        "Base weights as a JSON array: forgets weights written to single positions",
    ),
    ControlDecl::new(
        "degree",
        DeclKind::Number {
            min: -127.0,
            max: 127.0,
        },
        RtValue::F32(0.0),
        "Scale degree at a position",
    )
    .clamped(-127.0, 127.0)
    .whole()
    .indexed(MAX_DEGREES as u16)
    .listed_below("degree_count"),
    ControlDecl::new(
        "note_weight",
        DeclKind::Number {
            min: 0.0,
            max: 10.0,
        },
        RtValue::F32(1.0),
        "Probability weight of a position",
    )
    .clamped(0.0, 10.0)
    .indexed(MAX_DEGREES as u16)
    .listed_below("degree_count"),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);

pub(super) fn degree_index(position: usize) -> ControlIndex {
    ControlIndex(FIRST_DEGREE + position as u16)
}

pub(super) fn weight_index(position: usize) -> ControlIndex {
    ControlIndex(FIRST_WEIGHT + position as u16)
}

/// A control of a single position.
pub(super) enum Position {
    /// `degree.N`, at N.
    Degree(usize),
    /// `note_weight.N`, at N.
    Weight(usize),
}

/// Which position a single-position control is of, if it is one.
pub(super) fn position(control: ControlIndex) -> Option<Position> {
    let within = |first: u16| {
        let offset = control.0.checked_sub(first).map(usize::from);
        offset.filter(|&offset| offset < MAX_DEGREES)
    };
    within(FIRST_DEGREE)
        .map(Position::Degree)
        .or_else(|| within(FIRST_WEIGHT).map(Position::Weight))
}

/// A whole scale, as written: its first [`MAX_DEGREES`] degrees.
pub(super) struct Scale(pub(super) Vec<i32>);

/// Whole base weights, as written: the first [`MAX_DEGREES`].
pub(super) struct Weights(pub(super) Vec<f32>);

/// Reads `values` (an array, or its JSON text: the form a recorded write
/// leaves) as a list of `read`, refusing an element by its path
/// (`degrees[2]`), and keeps the first [`MAX_DEGREES`].
pub(super) fn list<T>(
    key: &str,
    values: &Value,
    mut read: impl FnMut(&Value) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    let parsed;
    let values = match values {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).map_err(|error| error.to_string())?;
            &parsed
        }
        values => values,
    };
    let Some(values) = values.as_array() else {
        return Err(format!("'{key}' expects an array of numbers, got {values}"));
    };
    let mut list = Vec::with_capacity(values.len().min(MAX_DEGREES));
    for (index, value) in values.iter().take(MAX_DEGREES).enumerate() {
        list.push(read(value).map_err(|refusal| format!("'{key}[{index}]' {refusal}"))?);
    }
    Ok(list)
}

/// A degree in a whole scale, clamped as a single one is.
pub(super) fn degree_of(value: &Value) -> Result<i32, String> {
    let degree = whole_number::<i32>(value).map_err(|refusal| refusal.to_string())?;
    Ok(degree.clamp(-127, 127))
}

/// A weight in whole weights. A negative one is 0, never chosen; one over the
/// 10 a single weight stops at is kept, since it only counts next to the rest.
pub(super) fn weight_of(value: &Value) -> Result<f32, String> {
    let weight = finite_f32(value).map_err(|refusal| refusal.to_string())?;
    Ok(weight.max(0.0))
}

/// A list as its control reads back: JSON text.
pub(super) fn shown<T: serde::Serialize>(list: &[T]) -> ControlValue {
    serde_json::to_string(list)
        .unwrap_or_else(|_| "[]".to_string())
        .into()
}

fn prepare_degrees(_: &ControlContext<'_>, value: &ControlValue) -> Prepared {
    let degrees = list(
        "degrees",
        &Value::String(value.as_string()?.into()),
        degree_of,
    )?;
    let shown = shown(&degrees);
    Ok((Payload::new(Scale(degrees)), shown))
}

fn prepare_weights(_: &ControlContext<'_>, value: &ControlValue) -> Prepared {
    let weights = list(
        "note_weights",
        &Value::String(value.as_string()?.into()),
        weight_of,
    )?;
    let shown = shown(&weights);
    Ok((Payload::new(Weights(weights)), shown))
}
