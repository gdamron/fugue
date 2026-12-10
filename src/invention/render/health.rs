//! Whether a render a host paces keeps up (see
//! [`crate::invention::render_health`]): the browser player's worklet marks
//! its engine paced; every other render is not, reads no clock and is never
//! short of time.

use super::RenderEngine;
use crate::invention::graph::SignalGraph;
use crate::invention::render_health::{GraphCounts, Pacing, TailCount};
use crate::{ForcedSlow, RenderReport, RuntimeStatus};

/// An engine's pacing, its hook, and what it counted since the invention
/// loaded.
pub(super) struct EngineHealth {
    paced: bool,
    forced_slow: ForcedSlow,
    pacing: Pacing,
    tails: TailCount,
    late_renders: u64,
}

impl EngineHealth {
    pub(super) fn new(sample_rate: u32) -> Self {
        Self {
            paced: false,
            forced_slow: ForcedSlow::Off,
            pacing: Pacing::new(sample_rate),
            tails: TailCount::default(),
            late_renders: 0,
        }
    }

    /// A new invention: windows start again from its first render, and
    /// every count from 0. A reload never comes here, so keeps them.
    pub(super) fn loaded(&mut self, sample_rate: u32) {
        self.pacing = Pacing::new(sample_rate);
        self.tails = TailCount::default();
        self.late_renders = 0;
    }

    /// Whether the render is short of time: only ever while paced.
    pub(super) fn short(&self) -> bool {
        self.paced && self.pacing.short()
    }

    /// After a render of `graph`, before its window is counted: takes in
    /// the tails it retired, as retired short of time when it was.
    pub(super) fn count_tails(&mut self, graph: &SignalGraph) {
        let short = self.short();
        self.tails.fold(GraphCounts::of(graph).tails_retired, short);
    }

    /// The report for `graph` now.
    fn report(&self, graph: &SignalGraph) -> RenderReport {
        let counts = GraphCounts::of(graph);
        let tails = self.tails.folded(counts.tails_retired, self.short());
        RenderReport {
            voices_resting: counts.resting,
            voices_awake: counts.awake(),
            tails_retired: tails.total,
            tails_retired_short_of_time: tails.short,
            short_of_time: self.short(),
            time_share: self.pacing.share().filter(|_| self.paced),
            late_renders: self.late_renders,
        }
    }

    /// As a render starts: when, if it is measured or slowed.
    #[inline]
    pub(super) fn begin(&self) -> Option<f64> {
        self.pacing.begin(self.paced, self.forced_slow)
    }

    /// As a render of `frames` frames that [`Self::begin`] started ends.
    #[inline]
    pub(super) fn end(&mut self, started: Option<f64>, frames: usize) {
        (self.pacing).end(started, frames, self.paced, self.forced_slow);
    }
}

impl RenderEngine {
    /// Marks this render as one a device waits on (the player's worklet,
    /// rendering each quantum as it is due), or not. A paced render
    /// measures how long each render takes against the audio it makes,
    /// over windows of one second of audio, and retires tails at 60 dB
    /// while it is short of time (see [`Self::set_retire_threshold`]). Off
    /// by default: an unpaced render reads no clock and is never short of
    /// time, however slow.
    pub fn set_paced(&mut self, on: bool) {
        self.health.paced = on;
    }

    /// Whether this render is one a device waits on (see [`Self::set_paced`]).
    pub fn paced(&self) -> bool {
        self.health.paced
    }

    /// Test hook: makes each render slow on purpose (see [`ForcedSlow`]),
    /// from the next render, bounded (see [`ForcedSlow::bounded`]). A
    /// paced render measures the spin; an unpaced one only spins, and
    /// renders exactly what it would without it.
    pub fn set_forced_slow(&mut self, slow: ForcedSlow) {
        self.health.forced_slow = slow.bounded();
    }

    /// Notes that a render ran late: its audio reached the device after it
    /// was due. The host that plays the render can tell; the engine cannot.
    /// Counted in [`RenderReport::late_renders`] until the next load.
    pub fn record_late_render(&mut self) {
        self.health.late_renders += 1;
    }

    /// The runtime's status, with the render's report while an invention
    /// is loaded.
    pub fn status(&self) -> RuntimeStatus {
        let mut status = self.snapshot().status();
        status.render = (self.graph.as_ref())
            .map(|graph| self.health.report(&graph.lock().unwrap()));
        status
    }

    /// Whether the render is short of time, and its last 1 s share.
    #[cfg(test)]
    pub(crate) fn time_health(&self) -> (bool, Option<f64>) {
        let report = self.status().render.unwrap_or_default();
        (report.short_of_time, report.time_share)
    }
}
