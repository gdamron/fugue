//! What a render reports about keeping up: [`RenderReport`], in a status.

use serde::{Deserialize, Serialize};

use crate::invention::graph::SignalGraph;

/// How a loaded piece's render is keeping up, and what it did about it:
/// [`RuntimeStatus::render`](crate::RuntimeStatus::render). Counts start at
/// 0 when a piece is loaded and carry through a reload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct RenderReport {
    /// Development instances, at any depth and each voice of a voiced
    /// instance counted, resting through the last block rendered (live: as
    /// the audio thread last published, about every 100 ms of audio).
    pub voices_resting: u64,
    /// Development instances, counted alike, not resting through it.
    pub voices_awake: u64,
    /// Tails retired since the piece was loaded.
    pub tails_retired: u64,
    /// Of [`Self::tails_retired`], those retired while short of time (at the
    /// tighter threshold).
    pub tails_retired_short_of_time: u64,
    /// Whether the render is short of time: a device waits on it, and it
    /// spends over 70% of its audio's duration rendering it (see
    /// `crate::invention::render_health`).
    pub short_of_time: bool,
    /// The last completed 1 s window's render time over its duration;
    /// `null` before the first window, or when no device paces the render.
    #[serde(default)]
    pub time_share: Option<f64>,
    /// Renders that finished after their audio was due, since the piece
    /// was loaded. Live: the device's xruns plus its missed deadlines. In a
    /// browser: what the host recorded (see
    /// [`RenderEngine::record_late_render`](crate::RenderEngine::record_late_render)).
    pub late_renders: u64,
}

/// What a graph's modules count now, in one pass: tails retired (by its
/// modules since each was built, and by those edits replaced or removed),
/// instances resting, and instances. Audio thread: one virtual
/// call per module and count, recursing into developments; nothing
/// allocated, freed or locked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GraphCounts {
    pub(crate) tails_retired: u64,
    pub(crate) resting: u64,
    pub(crate) instances: u64,
}

impl GraphCounts {
    pub(crate) fn of(graph: &SignalGraph) -> Self {
        let mut counts = Self {
            tails_retired: graph.tails_retired_gone,
            ..Self::default()
        };
        for instance in graph.modules.values() {
            let module = instance.module();
            counts.tails_retired += module.tails_retired();
            counts.resting += module.resting_instances() as u64;
            counts.instances += module.development_instances() as u64;
        }
        counts
    }

    /// Instances not resting.
    pub(crate) fn awake(&self) -> u64 {
        self.instances.saturating_sub(self.resting)
    }
}

/// Tails retired since a piece loaded, counted across changes to its graph,
/// as retired short of time or not. The graph keeps what a replaced or
/// removed module retired (see [`GraphCounts`]), so its count only grows;
/// what a removed module retired since the last fold is counted under the
/// short flag at the next.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TailCount {
    pub(crate) total: u64,
    pub(crate) short: u64,
    /// What the graph's modules counted at the last fold.
    seen: u64,
}

impl TailCount {
    /// Takes in what the graph's modules count `now`: the tails retired
    /// since the last fold, counted as retired short of time when `short`.
    /// A count that fell (never, short of a new graph) is the new start.
    pub(crate) fn fold(&mut self, now: u64, short: bool) {
        let retired = now.saturating_sub(self.seen);
        self.total += retired;
        if short {
            self.short += retired;
        }
        self.seen = now;
    }

    /// [`Self::fold`], without keeping it: what the counts would be.
    pub(crate) fn folded(mut self, now: u64, short: bool) -> Self {
        self.fold(now, short);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_count_keeps_what_a_rebuilt_module_took_with_it() {
        let mut count = TailCount::default();
        count.fold(2, false);
        count.fold(3, true);
        // A module that had counted two is rebuilt.
        count.fold(1, false);
        assert_eq!((count.total, count.short), (3, 1));
        count.fold(2, true);
        assert_eq!((count.total, count.short), (4, 2));
        assert_eq!(count.folded(4, false).total, 6);
        assert_eq!(count.total, 4);
    }
}
