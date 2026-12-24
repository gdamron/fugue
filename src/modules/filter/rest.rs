//! What a filter says so the development instance holding it can rest (see
//! `crate::traits::rest`): a lowpass, highpass or bandpass forgets the state
//! it was left in at the rate its slowest pole decays, so run again on its
//! running input for long enough it plays as if it had never stopped. How
//! long depends on how far its cutoff (toward either end: the slowest poles
//! sit near 0 Hz and near Nyquist) and how high its resonance can go while
//! the instance rests, which its inputs' bounds say.

use super::response::SECOND_STAGE_DAMPING;
use super::shape::classic_prewarp;
use super::Filter;
use crate::traits::rest::{InputBounds, Skip};

/// Input ports by index.
const CUTOFF: usize = 1;
const CUTOFF_MOD: usize = 2;
const RESONANCE: usize = 3;

/// How far stale state must decay, relative to what it held: -120 dB, still
/// 20 dB under the -80 dBFS a difference may reach with a resonant state
/// holding ten times full scale.
const FORGOTTEN: f64 = 1.0e-6;

/// The longest warm-up worth running: past it (a cutoff tens of hertz low,
/// a resonance near ringing) the instance is cheaper awake.
const LONGEST: f64 = 2048.0;

impl Filter {
    /// Settles, over the frames its slowest pole takes to forget, for a
    /// lowpass, highpass or bandpass nothing is gliding or fading in.
    pub(super) fn rest_skip(&self, bounds: &dyn InputBounds) -> Skip {
        let playing = &self.playing;
        let still = !self.glide.is_gliding()
            && !self.type_fade.is_fading()
            && !self.engaged.is_fading()
            && !playing.steep.is_fading()
            && playing.filter_type == self.filter_type
            && !playing.filter_type.is_eq();
        if !still {
            return Skip::Never;
        }
        let Some((lowest, highest, resonance)) = self.extremes(bounds) else {
            return Skip::Never;
        };
        // A stage's slowest pole is slowest at one end of the cutoffs it
        // can reach, never between.
        let steep = playing.steep.is_live();
        let mut radius: f64 = 0.0;
        for cutoff in [lowest, highest] {
            let g = f64::from(classic_prewarp(cutoff, self.sample_rate as f32));
            radius = radius.max(pole_radius(g, 2.0 * (1.0 - f64::from(resonance))));
            if steep {
                radius = radius.max(pole_radius(g, f64::from(SECOND_STAGE_DAMPING)));
            }
        }
        match settle_frames(radius, if steep { 4 } else { 2 }) {
            Some(frames) => Skip::Settles(frames),
            None => Skip::Never,
        }
    }

    /// The lowest and highest cutoffs and the highest resonance the filter
    /// can play while its inputs stay within `bounds`, as `process` limits
    /// them.
    fn extremes(&self, bounds: &dyn InputBounds) -> Option<(f32, f32, f32)> {
        // As `process` does: a patched cutoff is put in range before the
        // modulation is added, and the sum again after.
        let (base_low, base_high) = match self.inputs.cutoff_connected() {
            true => {
                let (low, high) = bounds.bounds(CUTOFF)?;
                (low.clamp(20.0, 20_000.0), high.clamp(20.0, 20_000.0))
            }
            false => (self.cutoff, self.cutoff),
        };
        let (low, high) = bounds.bounds(CUTOFF_MOD)?;
        let depth = self.cutoff_mod_depth;
        let (down, up) = (
            (low * depth).min(high * depth),
            (low * depth).max(high * depth),
        );
        let lowest = (base_low + down).clamp(20.0, 20_000.0);
        let highest = (base_high + up).clamp(20.0, 20_000.0);
        let resonance = match self.inputs.resonance_connected() {
            true => bounds.bounds(RESONANCE)?.1.clamp(0.0, 1.0),
            false => self.resonance,
        };
        Some((lowest, highest, resonance.clamp(0.0, 0.99)))
    }
}

/// The frames state held in `order` poles, none outside `radius`, takes
/// to decay under [`FORGOTTEN`]; `None` past [`LONGEST`] or when a pole
/// does not decay. Poles repeated, or nearly, decay slower than one alone:
/// after `n` frames what is left is bounded by `n^(order-1)·r^(n-order+1)`
/// (a constant the margin in `FORGOTTEN` covers), and nothing is left after
/// `order` frames once every pole sits at zero.
fn settle_frames(radius: f64, order: u32) -> Option<u32> {
    if radius.is_nan() || radius >= 1.0 {
        return None;
    }
    let held = f64::from(order - 1);
    // The frames solve `n = (held·ln n - ln FORGOTTEN) / -ln r`, rising and
    // concave in `n`: from any `n` above the answer each step stays above
    // it and closes in, so starting at the longest gives a bound, or one
    // past the longest when there is none within it.
    let mut frames = LONGEST;
    for _ in 0..3 {
        frames = (held * frames.ln() - FORGOTTEN.ln()) / -radius.ln() + held;
    }
    match frames <= LONGEST {
        true => Some((frames.ceil() as u32).max(order)),
        false => None,
    }
}

/// The radius of the slowest pole of one trapezoidal SVF stage with
/// prewarped gain `g` and damping `k`: the bilinear map of the analog
/// poles of `s² + k·s + 1`.
fn pole_radius(g: f64, k: f64) -> f64 {
    let discriminant = k * k - 4.0;
    let map = |re: f64, im: f64| {
        let (num_re, den_re) = (1.0 + g * re, 1.0 - g * re);
        let im = g * im;
        ((num_re * num_re + im * im) / (den_re * den_re + im * im)).sqrt()
    };
    if discriminant < 0.0 {
        map(-k / 2.0, discriminant.abs().sqrt() / 2.0)
    } else {
        let root = discriminant.sqrt();
        map((-k + root) / 2.0, 0.0).max(map((-k - root) / 2.0, 0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pad's filter, a 1500 Hz lowpass at resonance 0.18 at 48 kHz,
    /// forgets in about a block: its poles decay by about 0.85 a frame.
    #[test]
    fn the_pads_filter_forgets_within_a_few_milliseconds() {
        let g = f64::from(classic_prewarp(1500.0, 48_000.0));
        let radius = pole_radius(g, 2.0 * (1.0 - 0.18));
        assert!((radius - 0.851).abs() < 0.002, "radius {radius}");
    }

    /// Poles at zero still hold two frames of state per stage.
    #[test]
    fn poles_at_zero_settle_over_their_order() {
        assert_eq!(settle_frames(0.0, 2), Some(2));
        assert_eq!(settle_frames(0.0, 4), Some(4));
    }

    /// A repeated pole decays slower than one alone: `n·r^n` is under
    /// the target at the frames given.
    #[test]
    fn a_repeated_pole_is_given_time_to_decay() {
        let radius: f64 = 0.95;
        let frames = settle_frames(radius, 2).unwrap();
        let left = f64::from(frames) * radius.powf(f64::from(frames) - 1.0);
        assert!(left <= FORGOTTEN, "{frames} frames leave {left}");
        assert_eq!(settle_frames(0.9999, 2), None);
    }

    /// A patched cutoff past the top of the range, pulled down by its
    /// modulation, plays where `process` puts it: in range first, then
    /// lowered.
    #[test]
    fn a_cutoff_out_of_range_is_bounded_as_it_plays() {
        struct Held;
        impl InputBounds for Held {
            fn bounds(&self, port: usize) -> Option<(f32, f32)> {
                Some(match port {
                    CUTOFF => (25_000.0, 25_000.0),
                    CUTOFF_MOD => (-1.0, -1.0),
                    _ => (0.0, 0.0),
                })
            }
        }
        let mut filter = Filter::new(48_000);
        crate::Module::set_control(&mut filter, "cutoff_mod_depth", 19_980.0).unwrap();
        crate::Module::set_input_connected(&mut filter, CUTOFF, true);
        let (lowest, highest, _) = filter.extremes(&Held).unwrap();
        assert_eq!((lowest, highest), (20.0, 20.0));
    }

    /// A cutoff low and a resonance high decay slowly.
    #[test]
    fn a_low_ringing_filter_decays_slowly() {
        let g = f64::from(classic_prewarp(40.0, 48_000.0));
        assert!(pole_radius(g, 2.0 * (1.0 - 0.99)) > 0.9999);
    }

    /// Near Nyquist the poles slow again: a resonant cutoff high in a
    /// 32 kHz render decays slower than one in the middle.
    #[test]
    fn a_cutoff_near_nyquist_decays_slower_than_one_in_the_middle() {
        let k = 2.0 * (1.0 - 0.75);
        let radius = |hz: f32| pole_radius(f64::from(classic_prewarp(hz, 32_000.0)), k);
        assert!(
            radius(15_000.0) > radius(8_000.0),
            "{} {}",
            radius(15_000.0),
            radius(8_000.0)
        );
    }
}
