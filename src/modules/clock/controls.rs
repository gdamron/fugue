//! The Clock's declared controls.

use crate::control_request::{
    index_of, ControlDecl, ControlIndex, ControlTable, DeclKind, RtValue,
};
use crate::ControlWidget;

pub(super) const BPM: ControlIndex = index_of(DECLS, "bpm");
pub(super) const GATE_LENGTH: ControlIndex = index_of(DECLS, "gate_length");
pub(super) const RESET: ControlIndex = index_of(DECLS, "reset");
pub(super) const POSITION: ControlIndex = index_of(DECLS, "position");
pub(super) const ELAPSED: ControlIndex = index_of(DECLS, "elapsed");
pub(super) const BEATS_PER_BAR: ControlIndex = index_of(DECLS, "beats_per_bar");
pub(super) const BAR: ControlIndex = index_of(DECLS, "bar");
pub(super) const BEAT_IN_BAR: ControlIndex = index_of(DECLS, "beat_in_bar");
pub(super) const METER: ControlIndex = index_of(DECLS, "meter");

/// The most beats a bar may have.
pub(super) const MAX_BEATS_PER_BAR: i32 = 32;
/// The highest bar the clock reports (an integer control holds whole
/// numbers within 2^24): past it, it stays on this bar.
pub(super) const MAX_BAR: i32 = 1 << 24;

const DECLS: &[ControlDecl] = &[
    // Not clamped: tests and fast pulse clocks run far past the range
    // editors offer, as they always could.
    ControlDecl::new(
        "bpm",
        DeclKind::Number {
            min: 1.0,
            max: 300.0,
        },
        RtValue::F32(120.0),
        "Tempo in beats per minute",
    )
    .unit("BPM")
    .step(1.0)
    .precision(1)
    .label("Tempo")
    .widget(ControlWidget::Knob),
    ControlDecl::new(
        "gate_length",
        DeclKind::Number { min: 0.0, max: 1.0 },
        RtValue::F32(0.25),
        "Gate length as a fraction of the pulse",
    )
    .clamped(0.0, 1.0)
    .widget(ControlWidget::Slider),
    ControlDecl::new(
        "reset",
        DeclKind::Bool,
        RtValue::Bool(false),
        "Returns the clock to beat 0: its next sample is the first gate again",
    )
    .event(),
    ControlDecl::new(
        "position",
        DeclKind::Number {
            min: 0.0,
            max: f32::MAX,
        },
        RtValue::F32(0.0),
        "Beats since the first gate or the latest reset, as of the latest block",
    )
    .telemetry(),
    ControlDecl::new(
        "elapsed",
        DeclKind::Number {
            min: 0.0,
            max: f32::MAX,
        },
        RtValue::F32(0.0),
        "Beats counted since the clock started, across resets (a reset moves on \
         to the next whole beat), as of the latest block: where a view's playhead is",
    )
    .telemetry(),
    ControlDecl::new(
        "beats_per_bar",
        DeclKind::Integer {
            min: 0,
            max: MAX_BEATS_PER_BAR,
        },
        RtValue::I32(0),
        "Beats in a bar, 0 for no meter. A new meter takes over at the next \
         bar line; on a clock without one, at once",
    )
    .clamped(0.0, MAX_BEATS_PER_BAR as f32)
    .widget(ControlWidget::Stepper),
    ControlDecl::new(
        "bar",
        DeclKind::Integer {
            min: 0,
            max: MAX_BAR,
        },
        RtValue::I32(0),
        "The bar, from 1 at the latest reset, as of the latest block; 0 with no meter",
    )
    .telemetry(),
    ControlDecl::new(
        "beat_in_bar",
        DeclKind::Integer {
            min: 0,
            max: MAX_BEATS_PER_BAR,
        },
        RtValue::I32(0),
        "The beat within the bar, from 1, as of the latest block; 0 with no meter",
    )
    .telemetry(),
    ControlDecl::new(
        "meter",
        DeclKind::Integer {
            min: 0,
            max: MAX_BEATS_PER_BAR,
        },
        RtValue::I32(0),
        "Beats in the bar playing now: the meter in force, 0 for none",
    )
    .telemetry(),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);
