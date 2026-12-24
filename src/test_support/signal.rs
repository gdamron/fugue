//! What tests measure of a rendered signal.

/// The largest change between neighboring samples of `signal`: a click is
/// one far above what the signal itself makes.
pub(crate) fn largest_step(signal: &[f32]) -> f32 {
    signal
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

/// The loudest sample of `signal`, either side of zero.
pub(crate) fn peak(signal: &[f32]) -> f32 {
    signal.iter().fold(0.0, |most, x| most.max(x.abs()))
}

/// The mean power of `signal`.
fn power(signal: &[f32]) -> f32 {
    signal.iter().map(|x| x * x).sum::<f32>() / signal.len() as f32
}

/// The root mean square of `signal`.
pub(crate) fn rms(signal: &[f32]) -> f32 {
    power(signal).sqrt()
}

/// The mean power of `signal` in decibels: 0 dB for an RMS of 1.
pub(crate) fn power_db(signal: &[f32]) -> f32 {
    10.0 * power(signal).log10()
}

#[test]
fn the_largest_step_may_be_any_pair_and_go_either_way() {
    assert_eq!(largest_step(&[0.0, 0.25, 0.0, 0.5]), 0.5);
    assert_eq!(largest_step(&[0.5, -0.25, 0.0]), 0.75);
}

#[test]
fn the_peak_may_be_any_sample_and_below_zero() {
    assert_eq!(peak(&[0.5, -0.75, 0.25]), 0.75);
    assert_eq!(peak(&[0.5, -0.75, 1.0]), 1.0);
}

#[test]
fn rms_and_power_read_a_known_signal() {
    // Its mean square is 25 / 4.
    let signal = [3.0, -4.0, 0.0, 0.0];
    assert_eq!(rms(&signal), 2.5);
    assert!((power_db(&signal) - 7.9588).abs() < 1e-3);
    assert_eq!(power_db(&[1.0, -1.0]), 0.0);
}
