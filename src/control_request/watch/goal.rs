//! The beat a watch waits for: placed on its clock as the clock plays, and
//! placed again after a reset or a meter change.

use crate::control_request::request::{BeatSpec, Request, UNMETERED_BAR};
use crate::control_request::timeline::Timeline;

/// The beat a watch waits for, in its clock's positions.
#[derive(Clone, Copy)]
pub(super) enum Goal {
    /// [`BeatSpec::After`], until the watch is first passed over.
    After(f64),
    /// [`Self::Count`] set at the start of the pass that first saw it,
    /// before any request of that pass applied: not yet looked at.
    Armed { position: f64, beats_before: u64 },
    /// A position, as of when the clock had begun `beats_before` beats
    /// before its latest reset (see [`Timeline::beats_before`]).
    Count { position: f64, beats_before: u64 },
    /// [`BeatSpec::Grid`], and the beat it waits for next as of
    /// `beats_before`, once looked for.
    Grid {
        every: f64,
        offset: f64,
        repeat: bool,
        next: Option<(f64, u64)>,
    },
    /// [`BeatSpec::Bar`], and the bar line it waits for as of
    /// `beats_before` and the clock's [`Timeline::bar_lines_moved`], once
    /// looked for.
    Bar { next: Option<(f64, u64, u64)> },
}

impl Goal {
    pub(super) fn of(spec: BeatSpec) -> Self {
        match spec {
            BeatSpec::After(beats) => Self::After(f64::from(beats)),
            BeatSpec::Grid {
                every,
                offset,
                repeat,
            } => Self::Grid {
                every: f64::from(every),
                offset: f64::from(offset),
                repeat,
                next: None,
            },
            BeatSpec::Bar => Self::Bar { next: None },
        }
    }
}

/// Where a watch stands at a sample ([`Watch::due`]).
pub(super) enum Due {
    /// Its clock reaches its beat, at position `beat`, on sample `at`: this
    /// one, or for a beat already passed, an earlier one.
    On { beat: f64, at: u64 },
    /// Its beat is still to come: how many samples until it may be due, as
    /// far as the clock's tempo now says.
    In(Option<u64>),
    /// Its clock's position is no number, so reaches no beat.
    Never,
}

/// A request waiting for its beat.
pub(super) struct Watch {
    pub(super) request: Request,
    /// Its clock, in the order of its target's generation.
    pub(super) clock: usize,
    pub(super) goal: Goal,
    /// The sample it last applied at, if it repeats (or lost that beat to
    /// a higher rank).
    pub(super) applied: Option<u64>,
    /// Whether a repeat has settled: at the first beat it applied on.
    pub(super) settled: bool,
    /// The latest sample a repeat latched its clock on and lost the beat,
    /// reported as it ends if it never applied.
    pub(super) latched: Option<u64>,
}

impl Watch {
    /// Whether it is due at sample `now`, on `timeline`, its clock's.
    pub(super) fn due(&mut self, timeline: &dyn Timeline, now: u64) -> Due {
        let (beat, fresh) = self.target(timeline, now);
        let position = timeline.position();
        if beat.is_nan() || position.is_nan() {
            return Due::Never;
        }
        // A repeat applies once a sample at most, however its grid's
        // arithmetic rounds (a position past f64's integers stands still),
        // so the passes end.
        if self.applied != Some(now) {
            if !fresh && position >= beat {
                let at = missed_at(timeline, beat, now);
                return Due::On { beat, at };
            }
            if timeline.position_after(1) >= beat {
                return Due::On { beat, at: now };
            }
        }
        // Up to the sample before it reaches the beat; a repeat that
        // applied now waits a sample at least.
        let samples = timeline.samples_until(beat);
        Due::In(samples.map(|samples| (samples - 1).max(1)))
    }

    /// The position it waits for, and whether it was set just now (so a
    /// clock already past it has not missed it).
    fn target(&mut self, timeline: &dyn Timeline, now: u64) -> (f64, bool) {
        let begun = timeline.beats_before();
        match self.goal {
            Goal::After(beats) => {
                let position = timeline.position().max(0.0) + beats;
                self.goal = Goal::Count {
                    position,
                    beats_before: begun,
                };
                (position, true)
            }
            // Each reset since jumps the count to the next whole beat.
            Goal::Count {
                position,
                beats_before,
            } => (position - begun.saturating_sub(beats_before) as f64, false),
            Goal::Armed {
                position,
                beats_before,
            } => {
                self.goal = Goal::Count {
                    position,
                    beats_before,
                };
                (position - begun.saturating_sub(beats_before) as f64, true)
            }
            Goal::Grid {
                next: Some((next, beats_before)),
                ..
            } if beats_before == begun => (next, false),
            // Set again after a reset, from the new beat 0.
            Goal::Grid {
                every,
                offset,
                repeat,
                ..
            } => {
                let from = if self.applied == Some(now) {
                    timeline.position_after(1)
                } else {
                    timeline.position()
                };
                let next = grid_after(from, every, offset);
                self.goal = Goal::Grid {
                    every,
                    offset,
                    repeat,
                    next: Some((next, begun)),
                };
                (next, true)
            }
            Goal::Bar {
                next: Some((next, beats_before, moved)),
            } if beats_before == begun && moved == timeline.bar_lines_moved() => (next, false),
            Goal::Bar { .. } => {
                let from = timeline.position();
                let next = timeline
                    .next_bar_line(from)
                    .unwrap_or_else(|| grid_after(from, f64::from(UNMETERED_BAR), 0.0));
                self.goal = Goal::Bar {
                    next: Some((next, begun, timeline.bar_lines_moved())),
                };
                (next, true)
            }
        }
    }

    pub(super) fn repeats(&self) -> bool {
        matches!(self.goal, Goal::Grid { repeat: true, .. })
    }
}

/// The least `offset + m * every` past `from`.
pub(super) fn grid_after(from: f64, every: f64, offset: f64) -> f64 {
    let offset = offset.rem_euclid(every);
    let mut m = ((from - offset) / every).floor() + 1.0;
    if offset + (m - 1.0) * every > from {
        m -= 1.0;
    }
    if offset + m * every <= from {
        m += 1.0;
    }
    offset + m * every
}

/// The sample a clock now past `target` reached it at, estimated at its
/// current tempo: before `now`, unless a reset at `now` passed it (the
/// clock has not started since), which is on time.
pub(super) fn missed_at(timeline: &dyn Timeline, target: f64, now: u64) -> u64 {
    if timeline.position() < 0.0 {
        return now;
    }
    let rate = timeline.position_after(1) - timeline.position();
    let past = if rate > 0.0 && rate.is_finite() {
        ((timeline.position() - target) / rate).floor() as u64
    } else {
        0
    };
    now.saturating_sub(past.saturating_add(1))
}
