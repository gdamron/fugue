//! Reading the pitch and the offset of a rendered note.

use std::f64::consts::TAU;

/// How far, in cents, the Hann-windowed spectral peak of `x` lies from
/// `hz`, looking from `lowest` to `highest` cents around it. Read to a
/// tenth of a cent.
pub(crate) fn cents_from(x: &[f32], sample_rate: u32, hz: f32, lowest: f64, highest: f64) -> f32 {
    let n = x.len() as f64;
    let windowed: Vec<f64> = x
        .iter()
        .enumerate()
        .map(|(i, v)| f64::from(*v) * (0.5 - 0.5 * (TAU * i as f64 / n).cos()))
        .collect();
    let magnitude = |cents: f64| {
        let w = TAU * f64::from(hz) * (cents / 1200.0).exp2() / f64::from(sample_rate);
        // One turn of a phasor per frame, in place of a sine and cosine each.
        let (turn_re, turn_im) = (w.cos(), -w.sin());
        let (mut re, mut im) = (0.0f64, 0.0f64);
        let (mut p_re, mut p_im) = (1.0f64, 0.0f64);
        for v in &windowed {
            re += v * p_re;
            im += v * p_im;
            (p_re, p_im) = (
                p_re * turn_re - p_im * turn_im,
                p_re * turn_im + p_im * turn_re,
            );
        }
        re.hypot(im)
    };
    let best = |lo: f64, step: f64, steps: usize| {
        (0..=steps)
            .map(|i| lo + i as f64 * step)
            .max_by(|a, b| magnitude(*a).total_cmp(&magnitude(*b)))
            .unwrap()
    };
    let coarse = best(lowest, 2.0, ((highest - lowest) / 2.0).ceil() as usize);
    best(coarse - 2.0, 0.1, 40) as f32
}

/// The offset `x` sits at: its Hann-weighted mean, which a tone moves less
/// the more periods of it there are (a hundredth of its level at three
/// periods, a thousandth at eight), where a plain mean keeps a share of
/// the last, cut-off period.
pub(crate) fn offset(x: &[f32]) -> f32 {
    let n = x.len() as f64;
    let window = |i: usize| 0.5 - 0.5 * (TAU * i as f64 / n).cos();
    let sum: f64 = x
        .iter()
        .enumerate()
        .map(|(i, v)| f64::from(*v) * window(i))
        .sum();
    (sum / (0.5 * n)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decaying sine a known distance from the pitch asked about is read
    /// to within a tenth of a cent or so.
    #[test]
    fn reads_a_known_decaying_sine() {
        for (hz, off) in [(41.2f32, 0.0f64), (440.0, 17.3), (2093.0, -4.0)] {
            let played = f64::from(hz) * (off / 1200.0).exp2();
            let x: Vec<f32> = (0..24_000)
                .map(|i| {
                    let t = i as f64 / 48_000.0;
                    ((TAU * played * t).sin() * (-t / 0.3).exp()) as f32
                })
                .collect();
            let read = f64::from(cents_from(&x, 48_000, hz, -40.0, 40.0));
            assert!((read - off).abs() < 0.3, "{hz} Hz: read {read}, was {off}");
        }
    }

    /// A tone riding on an offset reads as the offset, whatever part of
    /// its last period the slice ends on.
    #[test]
    fn reads_the_offset_under_a_tone() {
        for (frames, within) in [(2_200, 0.01), (6_000, 0.001)] {
            let x: Vec<f32> = (0..frames)
                .map(|i| 0.01 + 0.5 * (TAU * 65.4 * i as f64 / 48_000.0).sin() as f32)
                .collect();
            let read = offset(&x);
            assert!((read - 0.01).abs() < 0.5 * within, "read {read}");
        }
    }
}
