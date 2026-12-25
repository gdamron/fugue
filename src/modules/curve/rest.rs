//! What a curve says so the development instance holding it can rest (see
//! `crate::traits::rest`): it keeps no state, so it plays only what its
//! input makes it play, and it is silent on a quiet input when its line
//! maps silence to zero.

use super::{Axis, Curve, VALUE_IN};
use crate::traits::rest::{Ports, Skip};

/// `value`, by bit.
const VALUE: Ports = 1 << VALUE_IN;

impl Curve {
    /// Always still: the points are config, not controls.
    pub(super) fn rest_skip(&self) -> Skip {
        Skip::Still(0)
    }

    /// Silent while its input stays quiet, when the line maps a quiet
    /// input to zero: a line through (0, 0), or on the pitch axis, one
    /// whose first point is at 0.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        let x = match self.axis {
            Axis::Linear => 0.0,
            Axis::Pitch => self.note_number(0.0),
        };
        (self.line.at(x) == 0.0).then_some(VALUE)
    }
}
