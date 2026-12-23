//! Render health on a live stream: the render function a backend calls
//! measures and slows itself, and publishes what it finds through atomics
//! a control thread reads. The audio thread owns the graph, so the counts
//! of what it holds (voices resting, tails retired) are published from
//! there too, never read by locking the graph. Each publication is one
//! coherent snapshot: a seqlock, whose writer never waits and whose reader
//! retries a bounded number of times to read a publication whole, then
//! falls back to the last it read whole.

use std::sync::atomic::{fence, AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::{GraphCounts, Pacing, RenderReport, RetireFractions, TailCount};
use crate::audio_thread::ControlLock;
use crate::invention::development::rest::retire::{RetiringScope, DEFAULT_THRESHOLD_DB};
use crate::invention::graph::SignalGraph;
use crate::modules::dac::ForcedSlowCell;
use crate::{AudioDiagnostics, ForcedSlow};

/// No share measured yet (a NaN no division gives).
const NO_SHARE: u64 = u64::MAX;

/// Publications of the graph's counts a second of audio.
const PUBLISHED_PER_SECOND: u32 = 10;

/// Reads a report tries, yielding between them, before it gives up on a
/// publication left half written (an audio thread suspended or gone).
const READ_TRIES: u32 = 1000;

/// What a live render shares with control threads: the hook they set, and
/// what the audio thread last published. Atomics only.
pub(crate) struct LiveHealth {
    forced_slow: ForcedSlowCell,
    /// Bumped to odd as a publication starts and to even as it ends.
    generation: AtomicU64,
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
    /// The last report read whole, for a read that finds a publication
    /// half written. Control threads only: the audio thread never takes it.
    last: ControlLock<RenderReport>,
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
            generation: AtomicU64::new(0),
            short: AtomicBool::new(false),
            share: AtomicU64::new(NO_SHARE),
            resting: AtomicU64::new(0),
            awake: AtomicU64::new(0),
            tails_retired: AtomicU64::new(0),
            tails_retired_short: AtomicU64::new(0),
            late_before: device.as_deref().map_or(0, late_renders),
            device,
            last: ControlLock::default(),
        }
    }

    /// Sets the hook, bounded (see [`ForcedSlow::bounded`]), from the next
    /// render. Control thread.
    pub(crate) fn set_forced_slow(&self, slow: ForcedSlow) {
        self.forced_slow.set(slow.bounded());
    }

    /// Makes `write`'s stores one publication: a reader sees all of them or
    /// none. Audio thread, the only writer: three stores and a fence more,
    /// never a wait.
    #[inline]
    fn publish(&self, write: impl FnOnce(&Self)) {
        let generation = self.generation.load(Ordering::Relaxed);
        (self.generation).store(generation.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        write(self);
        (self.generation).store(generation.wrapping_add(2), Ordering::Release);
    }

    /// What the audio thread last published, whole, and the device's late
    /// renders since the piece started. Control thread: retries while a
    /// publication is being written, yielding between tries; after
    /// [`READ_TRIES`], the last report it read whole (all zeros before the
    /// first), so a publication the audio thread left half written never
    /// holds up a status.
    pub(crate) fn report(&self) -> RenderReport {
        let late = (self.device.as_deref()).map_or(0, |device| {
            late_renders(device).saturating_sub(self.late_before)
        });
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for _ in 0..READ_TRIES {
            let generation = self.generation.load(Ordering::Acquire);
            if generation & 1 == 0 {
                let report = self.read(late);
                fence(Ordering::Acquire);
                if self.generation.load(Ordering::Relaxed) == generation {
                    *last = report.clone();
                    return report;
                }
            }
            std::thread::yield_now();
        }
        RenderReport {
            late_renders: late,
            ..last.clone()
        }
    }

    /// The published values as they stand, whole or not.
    fn read(&self, late_renders: u64) -> RenderReport {
        let load = |count: &AtomicU64| count.load(Ordering::Relaxed);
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
            late_renders,
        }
    }
}

/// The audio thread's side: owned by the render function.
pub(crate) struct LiveRender {
    health: Arc<LiveHealth>,
    paced: bool,
    pacing: Pacing,
    fractions: RetireFractions,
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
            fractions: RetireFractions::of(DEFAULT_THRESHOLD_DB),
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
            let fraction = self.fractions.at(self.pacing.short());
            let _retiring = RetiringScope::enter(Some(fraction));
            render(graph);
        }
        self.unpublished += frames as u64;
        let closes = self.paced && self.pacing.closes_with(frames);
        if closes || self.unpublished >= self.publish_every {
            self.publish(graph);
        }
        if self.pacing.end(started, frames, self.paced, slow) {
            let share = self.pacing.share().map_or(NO_SHARE, f64::to_bits);
            let short = self.pacing.short();
            self.health.publish(|health| {
                health.share.store(share, Ordering::Relaxed);
                health.short.store(short, Ordering::Relaxed);
            });
        }
    }

    /// Publishes what `graph` counts now. Audio thread: one pass over the
    /// graph's modules.
    pub(crate) fn publish(&mut self, graph: &SignalGraph) {
        self.unpublished = 0;
        let counts = GraphCounts::of(graph);
        self.tails.fold(counts.tails_retired, self.pacing.short());
        let tails = self.tails;
        self.health.publish(|health| {
            health.resting.store(counts.resting, Ordering::Relaxed);
            health.awake.store(counts.awake(), Ordering::Relaxed);
            (health.tails_retired).store(tails.total, Ordering::Relaxed);
            (health.tails_retired_short).store(tails.short, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader never takes half a publication: values the writer always
    /// publishes together read together, while it publishes as fast as it
    /// can.
    #[test]
    fn a_report_never_mixes_two_publications() {
        let health = Arc::new(LiveHealth::new(None));
        let enough = Arc::new(AtomicBool::new(false));
        let writer = std::thread::spawn({
            let (health, enough) = (health.clone(), enough.clone());
            move || {
                for n in (1..).take_while(|_| !enough.load(Ordering::Relaxed)) {
                    health.publish(|health| {
                        let store = |count: &AtomicU64| count.store(n, Ordering::Relaxed);
                        store(&health.tails_retired);
                        store(&health.resting);
                        store(&health.awake);
                        store(&health.tails_retired_short);
                        health.share.store((n as f64).to_bits(), Ordering::Relaxed);
                        health.short.store(n % 2 == 1, Ordering::Relaxed);
                    });
                }
            }
        });
        // Until reports of this many publications were read.
        let (mut read, mut last, mut mixed) = (0, 0, 0);
        while read < 1000 {
            let report = health.report();
            let n = report.tails_retired;
            let whole = RenderReport {
                voices_resting: n,
                voices_awake: n,
                tails_retired: n,
                tails_retired_short_of_time: n,
                short_of_time: n % 2 == 1,
                time_share: (n > 0).then_some(n as f64),
                late_renders: 0,
            };
            mixed += usize::from(report != whole);
            if n == last {
                std::thread::yield_now();
            }
            read += usize::from(n != last);
            last = n;
        }
        enough.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        assert_eq!(mixed, 0, "reports that mixed two publications");
    }

    /// The audio thread stops halfway through a publication: a report
    /// still returns, with the last publication it read whole.
    #[test]
    fn a_report_returns_while_a_publication_is_left_half_written() {
        let health = Arc::new(LiveHealth::new(None));
        health.publish(|health| health.tails_retired.store(5, Ordering::Relaxed));
        assert_eq!(health.report().tails_retired, 5);
        // Paused after its odd store, partway through its own stores.
        health.generation.fetch_add(1, Ordering::Relaxed);
        health.tails_retired.store(6, Ordering::Relaxed);
        let (done, reported) = std::sync::mpsc::channel();
        let reader = health.clone();
        std::thread::spawn(move || done.send(reader.report()).unwrap());
        let report = reported.recv_timeout(std::time::Duration::from_secs(10));
        let report = report.expect("a report waited on a stopped publication");
        assert_eq!(report.tails_retired, 5, "the last publication read whole");
    }
}
