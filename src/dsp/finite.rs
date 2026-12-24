//! What a processor does with a sample that is not a number.

/// `x`, or silence if it is infinite or not a number: one such sample would
/// otherwise stay in a filter or a delay for good.
#[inline]
pub(crate) fn finite_or_zero(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}
