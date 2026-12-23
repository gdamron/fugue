//! The chance module's declared controls. Every one changes only as the
//! audio thread applies a request, so a write lands between samples and
//! takes effect from the next step.

use crate::control_request::{
    index_of, options, ControlDecl, ControlIndex, ControlTable, DeclKind, RtValue,
};
use crate::modules::seeded_stream::seed_decl;
use crate::music::scales::{KEY_NAMES, KEY_SPELLINGS, SCALE_NAMES};

use super::rhythm::Mode;
use super::timing::Rate;

pub(super) const MODE: ControlIndex = index_of(DECLS, "mode");
pub(super) const BIAS: ControlIndex = index_of(DECLS, "bias");
pub(super) const SPREAD: ControlIndex = index_of(DECLS, "spread");
pub(super) const VALUE_BIAS: ControlIndex = index_of(DECLS, "value_bias");
pub(super) const STEPS: ControlIndex = index_of(DECLS, "steps");
pub(super) const KEY: ControlIndex = index_of(DECLS, "key");
pub(super) const SCALE: ControlIndex = index_of(DECLS, "scale");
pub(super) const LOW_NOTE: ControlIndex = index_of(DECLS, "low_note");
pub(super) const RANGE: ControlIndex = index_of(DECLS, "range");
pub(super) const REPETITION: ControlIndex = index_of(DECLS, "repetition");
pub(super) const LOOP_LENGTH: ControlIndex = index_of(DECLS, "loop_length");
pub(super) const SEED: ControlIndex = index_of(DECLS, "seed");
pub(super) const RATE: ControlIndex = index_of(DECLS, "rate");
pub(super) const JITTER: ControlIndex = index_of(DECLS, "jitter");

const MODES: &[&str] = &options(&Mode::CHOICES);
const RATES: &[&str] = &options(&Rate::CHOICES);

/// The longest repetition loop, in steps.
pub(super) const MAX_LOOP: usize = 16;

const fn unit(key: &'static str, default: f32, description: &'static str) -> ControlDecl {
    ControlDecl::new(
        key,
        DeclKind::Number { min: 0.0, max: 1.0 },
        RtValue::F32(default),
        description,
    )
    .clamped(0.0, 1.0)
}

const DECLS: &[ControlDecl] = &[
    ControlDecl::new(
        "mode",
        DeclKind::Choice(MODES),
        RtValue::U32(0),
        "Rhythm: complementary (one coin toss: gate_1 on heads, gate_2 on \
         tails), independent (a toss per gate) or divider (drum-like \
         patterns over 16 steps; bias adds weaker beats, so the gate rate \
         follows the beats' weights rather than bias, and a locked loop \
         whose length does not divide 16 repeats every lcm(length, 16) steps)",
    ),
    unit(
        "bias",
        0.5,
        "Rhythm: chance a gate fires on a step (complementary and independent); in divider, how often the weaker beats join, from never at 0 to always at 1",
    ),
    unit(
        "spread",
        0.5,
        "Melody: width of the values' range, from always value_bias (0) to anywhere (1)",
    ),
    unit("value_bias", 0.5, "Melody: where the values lean, 0 to 1"),
    unit(
        "steps",
        0.5,
        "Melody: below 1/3 smooth, to 0.5 stepped, from 0.5 quantized to key \
         and scale, narrowing toward the scale's strongest degrees at 1 (its tonic, \
         fifth and third; a chromatic scale's are a major triad)",
    ),
    ControlDecl::new(
        "key",
        DeclKind::Choice(KEY_NAMES),
        RtValue::U32(0),
        "Tonic of the scale pitches are quantized to",
    )
    .spellings(KEY_SPELLINGS),
    ControlDecl::new(
        "scale",
        DeclKind::Choice(SCALE_NAMES),
        RtValue::U32(0),
        "Scale pitches are quantized to",
    ),
    ControlDecl::new(
        "low_note",
        DeclKind::Number {
            min: 0.0,
            max: 127.0,
        },
        RtValue::F32(48.0),
        "MIDI note a value of 0 plays",
    )
    .clamped(0.0, 127.0)
    .whole()
    .note(),
    ControlDecl::new(
        "range",
        DeclKind::Number {
            min: 1.0,
            max: 48.0,
        },
        RtValue::F32(24.0),
        "Semitones a value of 1 lies above low_note",
    )
    .clamped(1.0, 48.0)
    .whole(),
    unit(
        "repetition",
        0.0,
        "0: every step new; middle: a loop that mutates; 1: a locked loop. \
         Shared by rhythm and melody",
    ),
    ControlDecl::new(
        "loop_length",
        DeclKind::Number {
            min: 1.0,
            max: MAX_LOOP as f32,
        },
        RtValue::F32(8.0),
        "Steps in the repetition loop",
    )
    .clamped(1.0, MAX_LOOP as f32)
    .whole(),
    seed_decl(
        "RNG seed: same seed, same output; setting it restarts the stream. \
         -1 is no seed (entropy). Controls hold 24 bits of integer: set a \
         full 64-bit seed in config.",
    ),
    ControlDecl::new(
        "rate",
        DeclKind::Choice(RATES),
        RtValue::U32(3),
        "Steps per clock pulse: div4 to div2 step every few pulses, x2 to x4 \
         subdivide each pulse (from the second pulse, once the clock's \
         period is known)",
    ),
    unit(
        "jitter",
        0.0,
        "Rhythm: delays each fired gate by a random amount, up to half a step",
    ),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);
