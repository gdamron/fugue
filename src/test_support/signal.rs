//! What tests measure of a rendered signal.

/// The largest change between neighbouring samples of `signal`: a click is
/// one far above what the signal itself makes.
pub(crate) fn largest_step(signal: &[f32]) -> f32 {
    signal
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}
