//! Reads a clock input as a period and a phase.

use super::ramp::CLOCK_HOLD;

/// Follows a clock input: the period between its last two rising edges,
/// and how far through the current one it is.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ClockFollower {
    high: bool,
    /// Samples since the last edge, once there has been one.
    since_edge: Option<u32>,
    /// The last measured period in samples, once there are two edges.
    period: Option<u32>,
}

impl ClockFollower {
    /// Reads one clock sample: whether it rose, and the phase through the
    /// period (`None` until a period is known).
    #[inline]
    pub(super) fn step(&mut self, value: f32) -> (bool, Option<f32>) {
        let high = value > 0.5;
        let rose = high && !self.high;
        self.high = high;
        if rose {
            if let Some(since) = self.since_edge {
                self.period = Some(since.saturating_add(1));
            }
            self.since_edge = Some(0);
        } else if let Some(since) = self.since_edge.as_mut() {
            *since = since.saturating_add(1);
        }
        let phase = match (self.since_edge, self.period) {
            (Some(since), Some(period)) => Some((since as f32 / period as f32).min(CLOCK_HOLD)),
            _ => None,
        };
        (rose, phase)
    }

    /// The clock's frequency over the sample rate, once measured.
    #[inline]
    pub(super) fn frequency(&self) -> Option<f64> {
        self.period.map(|p| 1.0 / f64::from(p))
    }

    /// Forgets the clock, as when it is unpatched.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_follower_measures_the_period_and_restarts_on_edges() {
        let mut clock = ClockFollower::default();
        let mut phases = Vec::new();
        for i in 0..300 {
            let (_, phase) = clock.step(if i % 100 < 10 { 1.0 } else { 0.0 });
            phases.push(phase);
        }
        assert_eq!(phases[50], None, "no period before the second edge");
        assert_eq!(phases[200], Some(0.0));
        assert_eq!(phases[250], Some(0.5));
        assert_eq!(clock.frequency(), Some(0.01));
    }

    /// A clock stopped for longer than its count holds is read as the
    /// longest period.
    #[test]
    fn an_edge_after_the_longest_wait_is_read() {
        let mut clock = ClockFollower {
            since_edge: Some(u32::MAX),
            ..ClockFollower::default()
        };
        assert_eq!(clock.step(1.0), (true, Some(0.0)));
        assert_eq!(clock.frequency(), Some(1.0 / f64::from(u32::MAX)));
    }
}
