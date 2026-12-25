//! What a gain curve says so the development instance holding it can rest
//! (see `crate::traits::rest`): it keeps no state but its controls'
//! glides, so while none glides it plays only what its input makes it
//! play.

use super::{gain_change, GainCurve, LEVEL_IN};
use crate::dsp::level_to_decibels;
use crate::traits::rest::{Ports, Skip};

/// `level`, by bit.
const LEVEL: Ports = 1 << LEVEL_IN;

impl GainCurve {
    fn gliding(&self) -> bool {
        self.threshold.is_gliding() || self.slope.is_gliding() || self.knee.is_gliding()
    }

    /// Still unless a control glides.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.gliding() {
            Skip::Never
        } else {
            Skip::Still(0)
        }
    }

    /// Silent while its level stays quiet, when silence asks for no change:
    /// below the threshold, as it is unless the threshold sits at the
    /// floor.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        if self.gliding() {
            return None;
        }
        let (t, s, w) = (
            self.threshold.value(),
            self.slope.value(),
            self.knee.value(),
        );
        (gain_change(level_to_decibels(0.0), t, s, w) == 0.0).then_some(LEVEL)
    }
}
