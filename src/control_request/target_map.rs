//! A map from one number range onto another: how a development control's
//! value lands in an inner control it reaches over a `target_range`.
//!
//! The source range runs `min` to `max`; the target runs from `from` (where
//! the source's `min` lands) to `to` (where its `max` lands), either way
//! round. Linear maps equal travel to equal differences, log to equal
//! ratios. The ends land exactly on the ends. Everything a write needs is
//! worked out when the map is built, so mapping a value is a few `f32`
//! operations (an `exp` for log): done as a write is made or a ramp steps,
//! never per sample. Allocation-, free- and lock-free.

/// How a map spreads travel over its target (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapScale {
    Linear,
    Log,
}

/// A map from `min`..`max` onto `from`..`to` (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TargetMap {
    min: f32,
    max: f32,
    from: f32,
    to: f32,
    /// For log: `ln(from)` and `ln(to / from)`.
    log: Option<(f32, f32)>,
}

impl TargetMap {
    /// The map from `(min, max)` onto `(from, to)`. Log needs both target
    /// ends above zero, and the source to span something; the loader
    /// refuses a definition asking otherwise, so here a log map that could
    /// not work falls back to linear rather than produce a NaN.
    pub(crate) fn new((min, max): (f32, f32), (from, to): (f32, f32), scale: MapScale) -> Self {
        let log = (scale == MapScale::Log && from > 0.0 && to > 0.0)
            .then(|| (from.ln(), (to / from).ln()));
        Self {
            min,
            max,
            from,
            to,
            log,
        }
    }

    /// Where `value`, held within the source range, lands in the target.
    #[inline]
    pub(crate) fn forward(&self, value: f32) -> f32 {
        let span = self.max - self.min;
        let t = match span > 0.0 {
            true => (value - self.min) / span,
            false => 0.0,
        };
        if t.is_nan() || t <= 0.0 {
            return self.from;
        }
        if t >= 1.0 {
            return self.to;
        }
        match self.log {
            Some((ln_from, ln_ratio)) => (ln_from + t * ln_ratio).exp(),
            None => self.from * (1.0 - t) + self.to * t,
        }
    }

    /// The source value that lands on `target`, a value in the target's
    /// units held to the target's span first, so the answer is always
    /// within the source range. As a development builds, and once as one
    /// of a piece's own controls starts.
    pub(crate) fn inverse(&self, target: f32) -> f32 {
        let (low, high) = (self.from.min(self.to), self.from.max(self.to));
        let target = target.max(low).min(high);
        // The ends land exactly on the ends, as they do going forward.
        if target == self.from {
            return self.min;
        }
        if target == self.to {
            return self.max;
        }
        let t = match self.log {
            Some((ln_from, ln_ratio)) if ln_ratio != 0.0 => (target.ln() - ln_from) / ln_ratio,
            _ if self.to != self.from => (target - self.from) / (self.to - self.from),
            _ => 0.0,
        };
        let t = t.clamp(0.0, 1.0);
        if t.is_nan() || t <= 0.0 {
            return self.min;
        }
        if t >= 1.0 {
            return self.max;
        }
        self.min * (1.0 - t) + self.max * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_maps_ends_to_ends_and_runs_either_way() {
        let up = TargetMap::new((0.0, 1.0), (200.0, 2000.0), MapScale::Linear);
        let down = TargetMap::new((0.0, 1.0), (4000.0, 400.0), MapScale::Linear);
        assert_eq!(up.forward(0.25), 650.0);
        assert_eq!(down.forward(0.25), 3100.0);
        assert_eq!((up.forward(0.0), up.forward(1.0)), (200.0, 2000.0));
        assert_eq!((down.forward(0.0), down.forward(1.0)), (4000.0, 400.0));
        assert_eq!(up.forward(-1.0), 200.0);
        assert_eq!(down.forward(9.0), 400.0);
        assert_eq!(up.inverse(650.0), 0.25);
        assert_eq!(down.inverse(3100.0), 0.25);
        assert_eq!((up.inverse(10.0), up.inverse(5000.0)), (0.0, 1.0));
    }

    #[test]
    fn log_maps_equal_travel_to_equal_ratios_with_exact_ends() {
        let up = TargetMap::new((0.0, 1.0), (200.0, 2000.0), MapScale::Log);
        let down = TargetMap::new((0.0, 1.0), (4000.0, 400.0), MapScale::Log);
        assert!((up.forward(0.5) - 632.4555).abs() < 0.1);
        assert!((down.forward(0.25) - 2249.4).abs() < 1.0);
        assert_eq!((up.forward(0.0), up.forward(1.0)), (200.0, 2000.0));
        assert_eq!((down.forward(0.0), down.forward(1.0)), (4000.0, 400.0));
        assert!((up.inverse(632.4555) - 0.5).abs() < 1e-5);
        assert_eq!(down.inverse(0.0), 1.0);
    }

    #[test]
    fn a_source_not_starting_at_zero_maps_by_its_own_span() {
        let map = TargetMap::new((-1.0, 3.0), (0.5, 5.0), MapScale::Linear);
        assert_eq!(map.forward(1.0), 2.75);
        assert_eq!(map.inverse(2.75), 1.0);
    }
}
