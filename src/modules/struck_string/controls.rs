//! The struck string's declared controls.

use crate::control_request::{ControlDecl, ControlIndex, ControlTable, DeclKind, RtValue};
use crate::dsp::physical::MAX_STRINGS;

pub(super) const FREQUENCY: ControlIndex = ControlIndex(0);
pub(super) const VELOCITY: ControlIndex = ControlIndex(1);
pub(super) const HARDNESS: ControlIndex = ControlIndex(2);
pub(super) const WEIGHT: ControlIndex = ControlIndex(3);
pub(super) const POSITION: ControlIndex = ControlIndex(4);
pub(super) const STIFFNESS: ControlIndex = ControlIndex(5);
pub(super) const STRING_COUNT: ControlIndex = ControlIndex(6);
pub(super) const DETUNE: ControlIndex = ControlIndex(7);
pub(super) const DECAY: ControlIndex = ControlIndex(8);
pub(super) const BRIGHTNESS: ControlIndex = ControlIndex(9);
pub(super) const MUTE: ControlIndex = ControlIndex(10);
pub(super) const RELEASE: ControlIndex = ControlIndex(11);
pub(super) const LEVEL: ControlIndex = ControlIndex(12);

/// The pitch range, in Hz: the lowest and highest piano keys, with room
/// either side.
pub(super) const LOWEST_HZ: f32 = 20.0;
pub(super) const HIGHEST_HZ: f32 = 4200.0;

/// Where the hammer can land, as a fraction of the string from its end.
pub(super) const NEAREST_END: f32 = 0.02;
pub(super) const MIDDLE: f32 = 0.5;

/// The detune range, in cents from the pitch to an outer string.
pub(super) const WIDEST_DETUNE: f32 = 50.0;

/// The `release` range, in seconds; its top leaves the strings undamped.
pub(super) const SHORTEST_RELEASE: f32 = 0.01;
pub(super) const UNDAMPED: f32 = 10.0;

/// A 0-to-1 number.
const fn unit(key: &'static str, default: f32, description: &'static str) -> ControlDecl {
    ControlDecl::new(
        key,
        DeclKind::Number { min: 0.0, max: 1.0 },
        RtValue::F32(default),
        description,
    )
    .precision(3)
    .clamped(0.0, 1.0)
}

const DECLS: &[ControlDecl] = &[
    ControlDecl::new(
        "frequency",
        DeclKind::Number {
            min: LOWEST_HZ,
            max: HIGHEST_HZ,
        },
        RtValue::F32(261.63),
        "Pitch in Hz the strings take at the next strike; a ringing note keeps its own. When the frequency input is patched it overrides this",
    )
    .unit("Hz")
    .log()
    .precision(2)
    .clamped(LOWEST_HZ, HIGHEST_HZ),
    unit(
        "velocity",
        0.6,
        "How hard the hammer is thrown at the next strike: louder and brighter as it rises. Used when the velocity input is unpatched, or reads 0 or less at the strike",
    ),
    unit(
        "hardness",
        0.5,
        "The hammer's felt, read at the strike: soft felt (0) through a piano's (0.5) to metal (1). Harder is brighter",
    ),
    unit(
        "weight",
        0.5,
        "The hammer's weight, read at the strike: a heavier hammer stays on the strings longer, for a rounder, darker strike",
    ),
    ControlDecl::new(
        "position",
        DeclKind::Number {
            min: NEAREST_END,
            max: MIDDLE,
        },
        RtValue::F32(0.12),
        "Where the hammer lands, read at the strike, as a fraction of the string from its end: near the end (0.02) is bright and thin, the middle (0.5) hollow, missing every second partial",
    )
    .precision(3)
    .clamped(NEAREST_END, MIDDLE),
    unit(
        "stiffness",
        0.5,
        "How stiff the strings are, read at the strike: an ideal string (0, partials in whole multiples) through a piano's (0.5, partials a little sharp) to a bar (1, bell-like)",
    ),
    ControlDecl::new(
        "string_count",
        DeclKind::Integer {
            min: 1,
            max: MAX_STRINGS as i32,
        },
        RtValue::I32(3),
        "How many strings the hammer hits, 1 to 3, read at the strike. Strings sharing the bridge fade in two stages, fast and then slow",
    )
    .clamped(1.0, MAX_STRINGS as f32),
    ControlDecl::new(
        "detune",
        DeclKind::Number {
            min: 0.0,
            max: WIDEST_DETUNE,
        },
        RtValue::F32(0.5),
        "How far the strings are tuned apart, read at the strike: the outer two sit this many cents either side of the pitch. They beat and swell as they ring",
    )
    .unit("cents")
    .precision(1)
    .clamped(0.0, WIDEST_DETUNE),
    unit(
        "decay",
        0.5,
        "How long the strings ring, 0 to 1 (not seconds): a quarter as long at 0, four times as long at 1. Moves a ringing note",
    ),
    unit(
        "brightness",
        0.5,
        "How long the upper partials ring against the fundamental: they die fast at 0 and last at 1. Moves a ringing note",
    ),
    unit(
        "mute",
        0.0,
        "Felt resting on the strings even while the key is down: at 1 a note dies within a quarter of a second, dull. Moves a ringing note",
    ),
    ControlDecl::new(
        "release",
        DeclKind::Number {
            min: SHORTEST_RELEASE,
            max: UNDAMPED,
        },
        RtValue::F32(0.25),
        "Seconds the damper takes the strings down 60 dB once the gate falls; at its top (10) there is no damper and a released note rings on",
    )
    .unit("s")
    .log()
    .precision(2)
    .clamped(SHORTEST_RELEASE, UNDAMPED),
    unit("level", 1.0, "Output level, 0 to 1"),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);

/// Each control's starting value, in table order.
pub(super) fn defaults() -> impl Iterator<Item = RtValue> {
    DECLS.iter().map(|decl| decl.default)
}
