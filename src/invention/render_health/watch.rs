//! Turning the render reports a host reads into events.

use super::RenderReport;
use crate::RpcEventPayload;

/// Milliseconds at least between two `late_render` events.
const LATE_RENDER_EVERY_MS: f64 = 1000.0;

/// Watches the [`RenderReport`]s a host reads while a piece plays, and says
/// what changed between two observations as events: `time_short` when it
/// sees the render short of time and did not at the last, `time_recovered`
/// when the reverse, and `late_render` with the late renders since the
/// previous one, at most one a second. The counts the `late_render` events
/// carry add up to the report's `late_renders`.
///
/// Control thread: a daemon feeds it at its meter cadence, the browser
/// page from the worklet's readings. Shared by both, so both say the same.
/// It compares flags, so a crossing and its return between two observations
/// (more than a window of audio rendered between them, as a browser
/// catching up can) go untold.
#[derive(Clone, Debug, Default)]
pub struct RenderHealthWatch {
    /// Whether it last saw the render short of time.
    short: bool,
    /// Late renders already told.
    told: u64,
    /// Late renders the last report counted.
    seen: u64,
    /// Late renders an earlier piece counted and no event told yet.
    carried: u64,
    /// When it last told of late renders.
    last_told_ms: Option<f64>,
}

impl RenderHealthWatch {
    /// A watch for a piece that has just started: not short of time,
    /// nothing late.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts over for a new piece, whose counts start at 0: not short of
    /// time, and late renders counted from the next report's. Late renders
    /// the outgoing piece counted and no event told yet are kept, with when
    /// the last `late_render` was told, so they are told once, at the first
    /// observation a second or more after it, and the one-a-second rule
    /// holds across the reset.
    pub fn reset(&mut self) {
        *self = Self {
            carried: self.carried + (self.seen - self.told),
            last_told_ms: self.last_told_ms,
            ..Self::default()
        };
    }

    /// What `report`, read at `now_ms` (any clock in milliseconds that
    /// does not go back), says that the last one did not. Late renders
    /// waiting for the second since the last `late_render` to pass are
    /// told at the first observation after it.
    pub fn observe(&mut self, report: &RenderReport, now_ms: f64) -> Vec<RpcEventPayload> {
        let mut events = Vec::new();
        if report.short_of_time != self.short {
            self.short = report.short_of_time;
            let time_share = report.time_share.unwrap_or(0.0);
            events.push(match self.short {
                true => RpcEventPayload::TimeShort { time_share },
                false => RpcEventPayload::TimeRecovered { time_share },
            });
        }
        // Counts that went back belong to a piece loaded without a reset.
        self.told = self.told.min(report.late_renders);
        self.seen = report.late_renders;
        let owed = self.carried + (report.late_renders - self.told);
        let due = (self.last_told_ms).is_none_or(|last| now_ms - last >= LATE_RENDER_EVERY_MS);
        if owed > 0 && due {
            events.push(RpcEventPayload::LateRender { count: owed });
            self.told = report.late_renders;
            self.carried = 0;
            self.last_told_ms = Some(now_ms);
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(short: bool, late: u64) -> RenderReport {
        RenderReport {
            short_of_time: short,
            time_share: Some(0.8),
            late_renders: late,
            ..RenderReport::default()
        }
    }

    /// The late renders `events` tell.
    fn told(events: Vec<RpcEventPayload>) -> u64 {
        (events.iter())
            .map(|event| match event {
                RpcEventPayload::LateRender { count } => *count,
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn late_renders_held_back_within_a_second_are_told_after_it() {
        let mut watch = RenderHealthWatch::new();
        assert_eq!(told(watch.observe(&report(false, 1), 100.0)), 1);
        assert_eq!(told(watch.observe(&report(false, 3), 600.0)), 0);
        assert_eq!(told(watch.observe(&report(false, 3), 1099.0)), 0);
        assert_eq!(told(watch.observe(&report(false, 4), 1100.0)), 3);
        // A piece loaded without a reset counts from its own 0.
        assert_eq!(told(watch.observe(&report(false, 1), 2100.0)), 0);
        assert_eq!(told(watch.observe(&report(false, 2), 3100.0)), 1);
    }

    #[test]
    fn a_crossing_carries_the_share_it_was_seen_at() {
        let mut watch = RenderHealthWatch::new();
        assert_eq!(
            watch.observe(&report(true, 0), 0.0),
            vec![RpcEventPayload::TimeShort { time_share: 0.8 }]
        );
        assert!(watch.observe(&report(true, 0), 500.0).is_empty());
        assert_eq!(
            watch.observe(&report(false, 0), 1000.0),
            vec![RpcEventPayload::TimeRecovered { time_share: 0.8 }]
        );
    }

    /// A piece stopped with late renders still held back: they are told
    /// once, a second after the last `late_render`, beside the next
    /// piece's own, and no count is lost or told twice.
    #[test]
    fn a_reset_keeps_the_late_renders_still_held_back() {
        let mut watch = RenderHealthWatch::new();
        assert_eq!(told(watch.observe(&report(false, 3), 0.0)), 3);
        assert_eq!(told(watch.observe(&report(true, 5), 500.0)), 0);
        watch.reset();
        assert_eq!(told(watch.observe(&report(false, 0), 600.0)), 0);
        assert_eq!(told(watch.observe(&report(false, 1), 999.0)), 0);
        assert_eq!(told(watch.observe(&report(false, 1), 1000.0)), 3);
        assert_eq!(told(watch.observe(&report(false, 1), 2500.0)), 0);
        assert_eq!(told(watch.observe(&report(false, 2), 2600.0)), 1);
    }
}
