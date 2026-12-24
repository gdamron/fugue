//! Keeping a filter's or envelope's memory clean.

/// The quietest state kept: far below hearing, far above the subnormals.
const FLOOR: f32 = 1.0e-20;

/// `state`, or 0 when it has decayed far below hearing or is not a number.
///
/// A decaying state never reaches 0 in `f32`: it sticks in subnormal
/// numbers, which are slow and which a module must not output. And a state
/// fed back on itself would carry a NaN forever. An infinity is kept: a
/// filter, which subtracts its state from itself, turns it to a NaN on the
/// next sample and forgets it there, but an envelope that only decays would
/// hold it. [`flush_finite`] forgets it at once, for one comparison more,
/// which the drums' inner loops would feel.
#[inline]
pub(crate) fn flush(state: f32) -> f32 {
    // False for a NaN too.
    if state.abs() >= FLOOR {
        state
    } else {
        0.0
    }
}

/// [`flush`], forgetting an infinity at once too.
#[inline]
pub(crate) fn flush_finite(state: f32) -> f32 {
    if state.is_finite() && state.abs() >= FLOOR {
        state
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_below_the_floor_and_a_nan_are_forgotten() {
        for kept in [1.0e-20f32, -1.0e-19, 0.5, -3.0, f32::MAX] {
            assert_eq!((flush(kept), flush_finite(kept)), (kept, kept));
        }
        for lost in [0.9e-20, -1.0e-30, f32::NAN] {
            assert_eq!(flush(lost).to_bits(), 0.0f32.to_bits());
            assert_eq!(flush_finite(lost).to_bits(), 0.0f32.to_bits());
        }
        assert_eq!(flush_finite(f32::INFINITY), 0.0);
        assert_eq!(flush_finite(f32::NEG_INFINITY), 0.0);
    }
}
