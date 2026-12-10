//! Render health on a live stream: the render function a backend calls
//! measures and slows itself, and publishes what it finds through atomics
//! a control thread reads. The audio thread owns the graph, so the counts
//! of what it holds (voices resting, tails retired) are published from
//! there too, never read by locking the graph.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::{retire_fractions, GraphCounts, Pacing, RenderReport, TailCount};
use crate::invention::development::rest::retire::DEFAULT_THRESHOLD_DB;
use crate::invention::graph::SignalGraph;
use crate::modules::dac::ForcedSlowCell;
use crate::{AudioDiagnostics, ForcedSlow};

/// No share measured yet (a NaN no division gives).
const NO_SHARE: u64 = u64::MAX;

/// Publications of the graph's counts a second of audio.
const PUBLISHED_PER_SECOND: u32 = 10;

/// What a live render shares with control threads: the hook they set, and
/// what the audio thread last published. Atomics only.
pub(crate) struct LiveHealth {
    forced_slow: ForcedSlowCell,
    short: AtomicBool,
    /// The last completed window's share, as `f64` bits.
    share: AtomicU64,
    resting: AtomicU64,
    awake: AtomicU64,
    tails_retired: AtomicU64,
    tails_retired_short: AtomicU64,
    /// The device's callback timing, when a device paces the render.
    device: Option<Arc<AudioDiagnostics>>,
    /// The device's late renders before the piece started.
    late_before: u64,
}

/// The renders `device` counts late: its xruns and missed deadlines.
fn late_renders(device: &AudioDiagnostics) -> u64 {
    let snapshot = device.snapshot();
    snapshot.xrun_count + snapshot.missed_deadline_count
}

impl LiveHealth {
    /// For a stream on a device with `device`'s timing, or none. Control
    /// thread, before the stream starts.
    pub(crate) fn new(device: Option<Arc<AudioDiagnostics>>) -> Self {
        Self {
            forced_slow: ForcedSlowCell::default(),
            short: AtomicBool::new(false),
            share: AtomicU64::new(NO_SHARE),
            resting: AtomicU64::new(0),
            awake: AtomicU64::new(0),
            tails_retired: AtomicU64::new(0),
            tails_retired_short: AtomicU64::new(0),
            late_before: device.as_deref().map_or(0, late_renders),
            device,
        }
    }

    /// Sets the hook, bounded (see [`ForcedSlow::bounded`]), from the next
    /// render. Control thread.
    pub(crate) fn set_forced_slow(&self, slow: ForcedSlow) {
        self.forced_slow.set(slow.bounded());
    }

    /// What the audio thread last published, and the device's late renders
    /// since the piece started. Control thread.
    pub(crate) fn report(&self) -> RenderReport {
        let load = |count: &AtomicU64| count.load(Ordering::Relaxed);
        let late = (self.device.as_deref()).map_or(0, |device| {
            late_renders(device).saturating_sub(self.late_before)
        });
        RenderReport {
            voices_resting: load(&self.resting),
            voices_awake: load(&self.awake),
            tails_retired: load(&self.tails_retired),
            tails_retired_short_of_time: load(&self.tails_retired_short),
            short_of_time: self.short.load(Ordering::Relaxed),
            time_share: match load(&self.share) {
                NO_SHARE => None,
                bits => Some(f64::from_bits(bits)),
            },
            late_renders: late,
        }
    }
}

/// The audio thread's side: owned by the render function.
pub(crate) struct LiveRender {
    health: Arc<LiveHealth>,
    paced: bool,
    pacing: Pacing,
    /// The fractions of its peak a tail retires at, not short and short.
    fractions: (f32, f32),
    tails: TailCount,
    /// Frames between publications of the graph's counts.
    publish_every: u64,
    /// Frames since the last.
    unpublished: u64,
}

impl LiveRender {
    /// For a stream at `sample_rate`, `paced` when a device waits on it.
    /// Control thread, before the stream starts.
    pub(crate) fn new(health: Arc<LiveHealth>, sample_rate: u32, paced: bool) -> Self {
        Self {
            health,
            paced,
            pacing: Pacing::new(sample_rate),
            fractions: retire_fractions(DEFAULT_THRESHOLD_DB),
            tails: TailCount::default(),
            publish_every: u64::from((sample_rate / PUBLISHED_PER_SECOND).max(1)),
            unpublished: 0,
        }
    }

    /// Runs `render`, which renders `frames` frames of `graph`, retiring
    /// tails at the threshold for whether the render is short of time; then
    /// slows it as the hook asks and, when paced, measures it. Publishes
    /// the graph's counts about every 100 ms of audio and as a window
    /// closes, before the window can change whether it is short, so each
    /// tail retired counts under the threshold it retired at; and a
    /// window's result as it closes. Audio thread: two clock reads when
    /// measured or slowed, none otherwise; nothing allocated, freed or
    /// locked.
    #[inline]
    pub(crate) fn render(
        &mut self,
        graph: &mut SignalGraph,
        frames: usize,
        render: impl FnOnce(&mut SignalGraph),
    ) {
        let slow = self.health.forced_slow.get();
        let started = self.pacing.begin(self.paced, slow);
        {
            let _retiring = self.pacing.retiring(self.fractions);
            render(graph);
        }
        self.unpublished += frames as u64;
        let closes = self.paced && self.pacing.closes_with(frames);
        if closes || self.unpublished >= self.publish_every {
            self.publish(graph);
        }
        if self.pacing.end(started, frames, self.paced, slow) {
            let share = self.pacing.share().map_or(NO_SHARE, f64::to_bits);
            self.health.share.store(share, Ordering::Relaxed);
            (self.health.short).store(self.pacing.short(), Ordering::Relaxed);
        }
    }

    /// Publishes what `graph` counts now. Audio thread: one pass over the
    /// graph's modules.
    pub(crate) fn publish(&mut self, graph: &SignalGraph) {
        self.unpublished = 0;
        let counts = GraphCounts::of(graph);
        self.tails.fold(counts.tails_retired, self.pacing.short());
        let health = &self.health;
        health.resting.store(counts.resting, Ordering::Relaxed);
        health.awake.store(counts.awake(), Ordering::Relaxed);
        (health.tails_retired).store(self.tails.total, Ordering::Relaxed);
        (health.tails_retired_short).store(self.tails.short, Ordering::Relaxed);
    }
}
