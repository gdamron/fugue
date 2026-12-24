//! What tests measure of a rendered signal.

/// The largest change between neighboring samples of `signal`: a click is
/// one far above what the signal itself makes.
pub(crate) fn largest_step(signal: &[f32]) -> f32 {
    signal
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn the_largest_step_may_be_any_pair_and_go_either_way() {
    assert_eq!(largest_step(&[0.0, 0.25, 0.0, 0.5]), 0.5);
    assert_eq!(largest_step(&[0.5, -0.25, 0.0]), 0.75);
}
