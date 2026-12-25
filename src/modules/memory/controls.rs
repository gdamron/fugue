//! The memory's declared controls.

use crate::control_request::{
    index_of, ControlDecl, ControlIndex, ControlTable, DeclKind, RtValue,
};

pub(super) const VALUE: ControlIndex = index_of(DECLS, "value");
pub(super) const STORE: ControlIndex = index_of(DECLS, "store");
pub(super) const RESET: ControlIndex = index_of(DECLS, "reset");
pub(super) const STORED: ControlIndex = index_of(DECLS, "stored");

/// The furthest from 0 `value` is written: every whole number up to it is
/// exact.
pub(super) const LIMIT: f32 = (1 << 24) as f32;

const DECLS: &[ControlDecl] = &[
    ControlDecl::new(
        "value",
        DeclKind::Number {
            min: -LIMIT,
            max: LIMIT,
        },
        RtValue::F32(1.0),
        "What the next store remembers, when nothing is connected to the value input",
    )
    .clamped(-LIMIT, LIMIT),
    ControlDecl::new(
        "store",
        DeclKind::Bool,
        RtValue::Bool(false),
        "Trigger: a true write remembers the value now",
    )
    .event(),
    ControlDecl::new(
        "reset",
        DeclKind::Bool,
        RtValue::Bool(false),
        "Trigger: a true write goes back to start_value",
    )
    .event(),
    // A wire can carry any number, so its reading has no narrower range.
    ControlDecl::new(
        "stored",
        DeclKind::Number {
            min: f32::MIN,
            max: f32::MAX,
        },
        RtValue::F32(0.0),
        "What it remembers, as of the latest block",
    )
    .telemetry(),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);
