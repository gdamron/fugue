//! Ported from Mutable Instruments' `stmlib/dsp/dsp.h` (`SoftLimit` and
//! `SoftClip`; MIT, Copyright 2012 Emilie Gillet). See
//! THIRD_PARTY_NOTICES.md.

/// A gentle saturation: close to the input below about 0.5, reaching ±1 at
/// ±3 and held there beyond.
#[inline]
pub(crate) fn soft_clip(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_leaves_quiet_sound_be_and_never_passes_full_scale() {
        assert!((soft_clip(0.01) - 0.01).abs() < 1e-4);
        assert_eq!((soft_clip(3.0), soft_clip(-10.0)), (1.0, -1.0));
        let curve: Vec<f32> = (-400..=400).map(|i| soft_clip(i as f32 * 0.01)).collect();
        // Within rounding, where the curve is nearly flat.
        assert!(curve.windows(2).all(|w| w[0] <= w[1] + 1e-6));
        assert!(curve.iter().all(|y| y.abs() <= 1.0 + 1e-6));
    }
}
