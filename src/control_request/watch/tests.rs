//! Watches on their own, on a scripted timeline: when each applies, how
//! long the segment before it may run, a beat passed inside a segment
//! (applied late), resets, refusals, and remapping across an install.

use super::goal::grid_after;
use super::*;
use crate::alloc_counter::allocator_events;
use crate::control_request::pending::PendingStore;
use crate::control_request::timeline::first_sample_reaching;
use crate::control_request::{
    BeatTime, ControlIndex, OutcomeReceiver, RequestId, RtValue, BEFORE_START,
};
use crate::test_support::requests::{log, store_of};

const INSTALLED: u64 = 1;

/// A timeline moving `rate` beats a sample from `position`.
pub(super) struct Scripted {
    position: f64,
    rate: f64,
    beats_before: u64,
    /// The beats in a bar, for one keeping a meter.
    bar: Option<f64>,
    /// How many times its meter was set.
    meters: u64,
}

impl Scripted {
    /// One without a meter, `beats_before` beats begun before its beat 0.
    pub(super) fn at(position: f64, rate: f64, beats_before: u64) -> Self {
        Self {
            position,
            rate,
            beats_before,
            bar: None,
            meters: 0,
        }
    }
}

impl Timeline for Scripted {
    fn position(&self) -> f64 {
        self.position
    }

    fn position_after(&self, samples: u64) -> f64 {
        self.position + samples as f64 * self.rate
    }

    fn samples_until(&self, beat: f64) -> Option<u64> {
        first_sample_reaching(|k| self.position_after(k), beat, 2.0)
    }

    fn beats_before(&self) -> u64 {
        self.beats_before
    }

    fn latch(&mut self) {}

    fn next_bar_line(&self, from: f64) -> Option<f64> {
        self.bar.map(|bar| grid_after(from, bar, 0.0))
    }

    fn bar_lines_moved(&self) -> u64 {
        self.meters
    }
}

/// A scripted clock at module 0, recording the targets it applies to and
/// the clocks it latches.
struct Host {
    clock: Scripted,
    applied: Vec<usize>,
    latched: Vec<usize>,
    /// How many requests had applied each time the events were finished.
    finished: Vec<usize>,
    /// The sample each was due at, as it applied.
    dues: Vec<u64>,
}

impl Host {
    fn at(position: f64, rate: f64) -> Self {
        Self {
            clock: Scripted::at(position, rate, 0),
            applied: Vec::with_capacity(8),
            latched: Vec::with_capacity(8),
            finished: Vec::with_capacity(8),
            dues: Vec::with_capacity(8),
        }
    }

    /// Plays `samples` samples.
    fn play(&mut self, samples: u64) {
        self.clock.position = self.clock.position_after(samples);
    }
}

impl BeatHost for Host {
    fn timeline(&self, module_idx: usize) -> Option<&dyn Timeline> {
        (module_idx == 0).then_some(&self.clock as &dyn Timeline)
    }

    fn latch(&mut self, module_idx: usize) {
        self.latched.push(module_idx);
    }

    fn current(&mut self, _target: &ControlTarget) -> Option<f32> {
        Some(0.0)
    }

    fn kept(&self, _target: &ControlTarget, _standing: Standing) -> bool {
        true
    }

    fn overlaps(&self, a: &ControlTarget, b: &ControlTarget) -> bool {
        (a.module_idx, a.control) == (b.module_idx, b.control)
    }

    fn finish_events(&mut self) {
        self.finished.push(self.applied.len());
    }

    /// A request to the clock itself resets it.
    fn apply(
        &mut self,
        target: &ControlTarget,
        _standing: Option<Standing>,
        _value: RequestValue,
        outcomes: &mut Outcomes,
    ) -> Result<(), Outcome> {
        self.applied.push(target.module_idx);
        self.dues
            .extend(outcomes.take_applying().map(|applying| applying.due));
        if target.module_idx == 0 {
            let begun = (self.clock.position.floor() + 1.0) as u64;
            self.clock.beats_before += begun;
            self.clock.position = BEFORE_START;
        }
        Ok(())
    }
}

fn store() -> (PendingStore, OutcomeReceiver) {
    store_of(4, 64)
}

/// Request `id` to module `module_idx`, `beats` after its clock's position.
fn request(id: u64, module_idx: usize, beats: f32) -> Request {
    let target = ControlTarget {
        generation: INSTALLED,
        module_idx,
        control: ControlIndex(0),
    };
    let mut request = Request::new(target, RequestValue::Value(RtValue::F32(1.0)));
    request.when = When::Beat(BeatTime {
        clock: 0,
        spec: BeatSpec::After(beats),
        ramp: None,
    });
    request.id = RequestId(id);
    request
}

#[test]
fn a_beat_no_clock_reaches_is_refused() {
    for beats in [-0.5, f32::NAN, f32::INFINITY] {
        let request = request(1, 1, beats);
        assert_eq!(Watches::check(&request), Err(Refusal::Invalid), "{beats}");
    }
    assert_eq!(Watches::check(&request(1, 1, 0.0)), Ok(()));
    let mut timed = request(1, 1, 1.0);
    timed.when = When::AtSample(3);
    assert_eq!(Watches::check(&timed), Err(Refusal::Unsupported));
}

#[test]
fn a_watch_ends_each_segment_before_its_beat_and_applies_on_it() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    // From 0.5, at 1/128 a beat a sample: beat 2.5 is the 256th sample,
    // beat 1 the 64th.
    watches.insert(request(1, 1, 2.0), 0, &mut store.outcomes);
    watches.insert(request(2, 2, 0.5), 0, &mut store.outcomes);
    let mut host = Host::at(0.5, 1.0 / 128.0);
    let mut now = 1_000;
    let mut segments = Vec::new();
    while !watches.is_empty() {
        let (_, wait) = watches.pass(now, INSTALLED, &mut host, &mut store.outcomes);
        segments.extend(wait);
        host.play(wait.unwrap_or(1));
        now += wait.unwrap_or(1);
    }
    assert_eq!(segments, [63, 192]);
    assert_eq!(host.applied, [2, 1]);
    let applied = |at| Outcome::Applied { at };
    assert_eq!(log(&outcomes), [(2, applied(1_063)), (1, applied(1_255))]);
}

#[test]
fn a_pass_neither_allocates_nor_frees() {
    let (mut store, _outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(request(1, 1, 2.0), 0, &mut store.outcomes);
    watches.insert(request(2, 1, 0.0), 0, &mut store.outcomes);
    let mut host = Host::at(0.0, 0.01);
    let ((), allocs, frees) = allocator_events(|| {
        watches.pass(10, INSTALLED, &mut host, &mut store.outcomes);
    });
    assert_eq!((allocs, frees, watches.len()), (0, 0, 1));
}

#[test]
fn a_late_event_on_a_beat_finishes_before_a_later_late_write_applies() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    let mut note_off = request(1, 1, 4.0);
    note_off.event = true;
    watches.insert(note_off, 0, &mut store.outcomes);
    watches.insert(request(2, 1, 4.25), 0, &mut store.outcomes);
    // An event due on time finishes with its module, as it processes.
    let mut on_time = request(3, 2, 0.0);
    on_time.event = true;
    watches.insert(on_time, 0, &mut store.outcomes);
    let mut host = Host::at(1.0, 1.0 / 128.0);
    watches.pass(1_000, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!((host.applied.len(), host.finished.len()), (1, 0));
    // The tempo raced inside the segment: both beats passed in it.
    host.clock.position = 5.5;
    watches.pass(1_511, INSTALLED, &mut host, &mut store.outcomes);
    let log = log(&outcomes);
    let late = |id| {
        log.iter().any(|(seen, outcome)| {
            *seen == id && matches!(outcome, Outcome::AppliedLate { at: 1_511, .. })
        })
    };
    assert!(late(1) && late(2), "{log:?}");
    // The event finished once it applied, before the write due after it.
    assert_eq!(host.applied.len(), 3);
    assert_eq!(host.finished, [2]);
}

#[test]
fn a_beat_passed_inside_a_segment_applies_late_and_says_when_it_was_due() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(request(7, 1, 4.0), 0, &mut store.outcomes);
    let mut host = Host::at(1.0, 1.0 / 128.0);
    // Beat 5 is 512 samples away at this rate: the segment ends before it.
    let pass = watches.pass(1_000, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(511)));
    // The tempo doubled inside the segment: the 51 samples before this one
    // reached beat 5, the first of them at 1460.
    host.clock.position = 5.0 + 50.0 / 64.0;
    host.clock.rate = 1.0 / 64.0;
    let pass = watches.pass(1_511, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    let late = Outcome::AppliedLate {
        at: 1_511,
        due: 1_460,
    };
    assert_eq!(log(&outcomes), [(7, late)]);
    assert_eq!(host.dues, [1_460]);
    assert!(watches.is_empty());
}

#[test]
fn a_reset_counts_as_reaching_the_next_whole_beat() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(request(1, 1, 4.0), 0, &mut store.outcomes);
    let mut host = Host::at(0.25, 1.0 / 128.0);
    watches.pass(0, INSTALLED, &mut host, &mut store.outcomes);
    // Reset at 1.5: beats 0 and 1 begun, and the reset starts the third,
    // so beat 4.25 of the count is beat 2.25 of the clock now.
    host.clock = Scripted::at(BEFORE_START, 1.0 / 128.0, 2);
    let pass = watches.pass(500, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(287)));
    assert!(log(&outcomes).is_empty());
}

#[test]
fn a_reset_past_the_beat_reaches_it_on_time() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(request(1, 1, 0.5), 0, &mut store.outcomes);
    let mut host = Host::at(2.2, 1.0 / 128.0);
    watches.pass(0, INSTALLED, &mut host, &mut store.outcomes);
    // Reset at 2.5, short of beat 2.7: it starts beat 3 of the count.
    host.clock = Scripted::at(BEFORE_START, 1.0 / 128.0, 3);
    let pass = watches.pass(38, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    assert_eq!(log(&outcomes), [(1, Outcome::Applied { at: 38 })]);
}

#[test]
fn spans_count_from_the_pass_start_whatever_applies_first() {
    for reset_first in [true, false] {
        let (mut store, outcomes) = store();
        let mut watches = Watches::new(4);
        // A reset now and a level a quarter beat on, from 0.5: the reset
        // starts beat 1, past 0.75, so the level applies with it.
        let (reset, level) = (request(1, 0, 0.0), request(2, 1, 0.25));
        let order = if reset_first {
            [reset, level]
        } else {
            [level, reset]
        };
        for request in order {
            watches.insert(request, 0, &mut store.outcomes);
        }
        let mut host = Host::at(0.5, 1.0 / 128.0);
        while watches.pass(9, INSTALLED, &mut host, &mut store.outcomes).0 {}
        let mut got = log(&outcomes);
        got.sort_by_key(|(id, _)| *id);
        let applied = Outcome::Applied { at: 9 };
        assert_eq!(got, [(1, applied), (2, applied)], "{reset_first}");
        assert_eq!(host.latched, [0, 0], "each latches its clock");
    }
}

#[test]
fn a_watch_is_refused_when_its_ttl_runs_out_or_its_clock_keeps_no_timeline() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    let mut expiring = request(1, 1, 4.0);
    expiring.expires = Some(99);
    watches.insert(expiring, 0, &mut store.outcomes);
    let mut on_no_clock = request(2, 1, 4.0);
    on_no_clock.when = When::Beat(BeatTime {
        clock: 5,
        spec: BeatSpec::After(4.0),
        ramp: None,
    });
    watches.insert(on_no_clock, 5, &mut store.outcomes);
    let mut host = Host::at(0.0, 0.001);
    watches.pass(99, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(log(&outcomes), [(2, Outcome::Refused(Refusal::NoTimeline))]);
    watches.pass(100, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(log(&outcomes), [(1, Outcome::Refused(Refusal::Expired))]);
    assert!(watches.is_empty());
}

#[test]
fn a_full_store_refuses_another_watch() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(1);
    watches.insert(request(1, 1, 4.0), 0, &mut store.outcomes);
    assert!(watches.is_full(false));
    watches.insert(request(2, 1, 4.0), 0, &mut store.outcomes);
    assert_eq!(
        log(&outcomes),
        [(2, Outcome::Refused(Refusal::PendingFull))]
    );
}

#[test]
fn an_install_maps_target_and_clock_or_refuses_what_went_away() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    let older = |id, module_idx, clock: u32| {
        let mut request = request(id, module_idx, 1.0);
        request.target.generation = INSTALLED - 1;
        (request, clock as usize)
    };
    for (request, clock) in [older(1, 1, 0), older(2, 9, 0), older(3, 1, 9)] {
        watches.insert(request, clock, &mut store.outcomes);
    }
    let mut held = request(4, 7, 1.0);
    held.target.generation = INSTALLED + 1;
    watches.insert(held, 0, &mut store.outcomes);
    // Module 9 went away; the others moved up by one.
    watches.remap(
        INSTALLED,
        &mut store.outcomes,
        |generation, module_idx, _| {
            assert_eq!(generation, INSTALLED - 1);
            (module_idx != 9).then_some(module_idx + 1)
        },
    );
    assert_eq!(
        log(&outcomes),
        [
            (2, Outcome::Refused(Refusal::TargetGone)),
            (3, Outcome::Refused(Refusal::TimelineGone)),
        ]
    );
    assert_eq!(watches.clocks(INSTALLED).collect::<Vec<_>>(), [1]);
    assert_eq!(watches.clocks(INSTALLED + 1).collect::<Vec<_>>(), [0]);
}

mod bars;
mod cursor;
mod edges;
mod grids;
mod ramp;
mod ramps;
mod reserve;
mod table_ramps;
