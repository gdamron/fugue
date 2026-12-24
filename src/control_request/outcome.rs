//! What becomes of a request: the one point every request leaves the audio
//! thread's hands through ([`Outcomes`]), and the channel its outcome goes
//! back on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::chains::{Chains, RECENT};
use super::event::EventCounter;
use super::hold::Standing;
use super::request::{ControlTarget, Request, RequestId, RequestValue, When};
use super::staged::{Applying, Staging};
use crate::payload::{Retirer, MAX_RETIRES_PER_REQUEST};
use crate::spsc::{Producer, Ring};

/// Why a request was not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Its module was removed or rebuilt before it applied.
    TargetGone,
    /// The pending store had no room when it arrived.
    PendingFull,
    /// Its module does not accept requests for that control, or not of
    /// that kind (a payload where it declares a value).
    Unsupported,
    /// Its value is not one the control holds (a choice past its options).
    Invalid,
    /// Its `ttl` ran out before it could apply: the sample it would apply
    /// at is past its `expires` sample.
    Expired,
    /// It was timed by wall clock, and the engine has none to place it on
    /// (offline render).
    NoClock,
    /// It was timed in beats on a module that keeps no beat timeline (not
    /// a clock).
    NoTimeline,
    /// It was timed in beats on a clock that was removed or rebuilt before
    /// it applied.
    TimelineGone,
    /// It waited on a condition reading a module that was removed or
    /// rebuilt before it was met.
    SourceGone,
    /// It waited on another request applying, which settled without
    /// applying.
    ChainBroken,
    /// The invention stopped before it applied, or its audio did as a
    /// module panicked: refused by the host once the audio thread is gone
    /// or has failed, never by the audio thread.
    Stopped,
}

/// How a request left the audio thread's hands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Applied exactly at its due sample.
    Applied { at: u64 },
    /// Applied at `at`, the first segment start after its due sample `due`,
    /// which had already passed when it arrived (or when its generation
    /// installed).
    AppliedLate { at: u64, due: u64 },
    /// Lost to another request of its tier for the same control and
    /// sample: a later one, or one of higher priority.
    Superseded,
    /// Lost to a request of a higher tier for the same control and sample
    /// (see `control_request::hold`).
    Overridden,
    /// Not applied, for the reason given.
    Refused(Refusal),
}

impl Outcome {
    /// What a request due at `due` that applied at `at` reports: late when
    /// its sample had passed.
    #[inline]
    pub(super) fn applied(at: u64, due: u64) -> Self {
        if due < at {
            Self::AppliedLate { at, due }
        } else {
            Self::Applied { at }
        }
    }

    /// The sample it applied at, if it did.
    #[inline]
    pub(super) fn applied_at(self) -> Option<u64> {
        match self {
            Self::Applied { at } | Self::AppliedLate { at, .. } => Some(at),
            _ => None,
        }
    }

    /// Whether a request that `fires` (see [`Request::fires`]) applied past
    /// its sample: it then finishes ([`crate::Module::finish_events`])
    /// before anything else applies, so nothing after it reaches back to it.
    #[inline]
    pub(super) fn finishes(self, fires: bool) -> bool {
        fires && matches!(self, Self::AppliedLate { .. })
    }
}

impl From<Refusal> for Outcome {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// A request's outcome, and the sample it latched its clock on when it
/// was timed on a beat and refused or overridden there: the latch held,
/// though nothing applied, so the session's log records it.
pub(crate) type Settled = (RequestId, Outcome, Option<u64>);

/// Creates a channel for up to `capacity` outcomes (rounded up to a power
/// of two). Allocates once: call it on a control thread.
#[cfg(test)]
pub(crate) fn outcome_channel(capacity: usize) -> (OutcomeSender, OutcomeReceiver) {
    outcome_channel_reserving(capacity, 0)
}

/// A channel for up to `capacity` outcomes (rounded up to a power of
/// two), with `timed` more slots that only timed requests'
/// outcomes may take: an untimed one finding only those free is dropped.
/// While no more timed requests wait unreceived than `timed`, none of
/// their outcomes is ever dropped. Allocates once: call it on a control
/// thread.
pub(crate) fn outcome_channel_reserving(
    capacity: usize,
    timed: usize,
) -> (OutcomeSender, OutcomeReceiver) {
    let queue = Ring::with_capacity(capacity + timed);
    let dropped = Arc::new(EventCounter::new());
    let ended = Arc::new(AtomicBool::new(false));
    let producer = Producer::claim(Arc::clone(&queue));
    let untimed_room = producer.capacity() - timed;
    let sender = OutcomeSender {
        producer,
        untimed_room,
        dropped: Arc::clone(&dropped),
        ended: Arc::clone(&ended),
    };
    let receiver = OutcomeReceiver {
        queue,
        dropped,
        ended,
    };
    (sender, receiver)
}

/// The audio side's end: the pending store's `Outcomes` sends every
/// settled request's outcome through it.
pub(crate) struct OutcomeSender {
    producer: Producer<Settled>,
    /// Slots an untimed request's outcome may fill; the rest are timed
    /// requests' alone.
    untimed_room: usize,
    dropped: Arc<EventCounter>,
    ended: Arc<AtomicBool>,
}

impl OutcomeSender {
    /// Queues an outcome, with the sample a request timed in beats latched
    /// its clock on when it did not apply there (see [`Settled`]), or
    /// counts it dropped when no control thread has made room: the audio
    /// thread never waits for one. Wait-free, allocation-, free- and
    /// lock-free.
    pub(crate) fn send(&mut self, id: RequestId, outcome: Outcome, latched: Option<u64>) {
        if self.producer.queued() >= self.untimed_room {
            self.dropped.record();
            return;
        }
        self.send_timed(id, outcome, latched);
    }

    /// [`Self::send`] for a timed request's outcome, which may take the
    /// slots reserved for those too.
    pub(crate) fn send_timed(&mut self, id: RequestId, outcome: Outcome, latched: Option<u64>) {
        if self.producer.push((id, outcome, latched)).is_err() {
            self.dropped.record();
        }
    }

    /// Says no outcome will come after those sent so far: the audio side
    /// has failed (a module panicked), so what still waits never settles
    /// there. `Release`, so a receiver that sees it receives every outcome
    /// sent before (see [`OutcomeReceiver::ended`]). Wait-free,
    /// allocation-, free- and lock-free.
    pub(crate) fn end(&self) {
        self.ended.store(true, Ordering::Release);
    }
}

/// The control side's end, for front doors that report what became of the
/// requests they submitted. Clones share one queue: each outcome is
/// received once, by whichever clone pops it.
#[derive(Clone)]
pub(crate) struct OutcomeReceiver {
    queue: Arc<Ring<Settled>>,
    dropped: Arc<EventCounter>,
    ended: Arc<AtomicBool>,
}

impl OutcomeReceiver {
    /// The oldest outcome not yet received. Control thread only: takes the
    /// queue's consumer lock, which the audio side never touches.
    pub(crate) fn try_recv(&self) -> Option<Settled> {
        self.queue.pop()
    }

    /// Outcomes dropped because the queue was full (read it through an
    /// `EventCursor`).
    pub(crate) fn dropped(&self) -> &EventCounter {
        &self.dropped
    }

    /// Whether the audio side has sent its last outcome
    /// ([`OutcomeSender::end`]). Read it before receiving: once it is
    /// true, every outcome that will ever come is then in the queue, or
    /// dropped.
    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

/// Applies one request's value to its target at a [`Standing`] (none for an
/// event), as [`PendingStore::apply_due`](super::pending::PendingStore::apply_due)
/// describes: `Err` is what the request reports instead.
pub(crate) trait Apply:
    FnMut(&ControlTarget, Option<Standing>, RequestValue, &mut Outcomes) -> Result<(), Outcome>
{
}

impl<F> Apply for F where
    F: FnMut(&ControlTarget, Option<Standing>, RequestValue, &mut Outcomes) -> Result<(), Outcome>
{
}

/// What became of a request handed to its host ([`Outcomes::apply`]), which
/// [`Outcomes::record`] needs to say so.
#[must_use]
#[derive(Clone, Copy, Debug)]
pub(super) struct Report {
    applying: Applying,
    pub(super) outcome: Outcome,
    /// Its write was staged: it reports as it flushes.
    staged: bool,
}

impl Report {
    /// The sample a request timed in beats latched its clock on and did not
    /// apply: refused or overridden on its beat, the latch holds there all
    /// the same.
    pub(super) fn latched(&self) -> Option<u64> {
        let Applying { at, due, .. } = self.applying;
        (due == at && self.outcome.applied_at().is_none()).then_some(at)
    }
}

/// What a request applied whole left to its caller
/// ([`Outcomes::apply_request`]).
pub(super) struct Done {
    pub(super) target: ControlTarget,
    pub(super) outcome: Outcome,
    /// See [`Outcome::finishes`].
    pub(super) finishes: bool,
}

/// Where requests go once settled, and the retirer that takes every
/// payload the audio side does not keep.
///
/// # Retire room
///
/// A payload must never be dropped on the audio thread, and the
/// [`Retirer`] can only promise room it has, so each pending payload
/// request reserves [`MAX_RETIRES_PER_REQUEST`] retirements when it is
/// taken and releases them when it settles. The intake takes a payload
/// request only while [`Self::has_room_for_payload`]: the retirer's room
/// always covers every reservation, so no settle, remap or apply can retire
/// past it. A request carrying a plain value retires nothing and reserves
/// nothing (see `PendingStore::apply_due`).
pub(crate) struct Outcomes {
    pub(crate) retirer: Retirer,
    /// Retirements reserved by pending payload requests.
    reserved: usize,
    sender: OutcomeSender,
    /// Every settle, for the conditions waiting on one.
    pub(crate) chains: Chains,
    /// What is staged, and for which request (see [`super::staged`]).
    pub(super) staging: Staging,
}

impl Outcomes {
    pub(super) fn new(retirer: Retirer, sender: OutcomeSender) -> Self {
        Self {
            retirer,
            reserved: 0,
            sender,
            chains: Chains::new(RECENT),
            staging: Staging::default(),
        }
    }

    /// Whether the retirer has room for one more pending payload request
    /// on top of those already reserved.
    pub(crate) fn has_room_for_payload(&self) -> bool {
        self.retirer
            .has_room(self.reserved + MAX_RETIRES_PER_REQUEST)
    }

    /// Reserves retire room for a request just taken: call it before the
    /// request is inserted or settled, and only once
    /// [`Self::has_room_for_payload`] said there is room for a payload.
    pub(crate) fn reserve(&mut self, request: &Request) {
        if request.value.is_payload() {
            self.reserved += MAX_RETIRES_PER_REQUEST;
        }
    }

    /// Applies the request `applying` names with `apply`, which may stage
    /// its write. Nothing is sent: [`Self::record`] does, given the report.
    #[inline]
    pub(super) fn apply(
        &mut self,
        applying: Applying,
        apply: impl FnOnce(&mut Self) -> Result<(), Outcome>,
    ) -> Report {
        let (applied, staged) = self.staging(applying, apply);
        let outcome = match applied {
            Ok(()) => Outcome::applied(applying.at, applying.due),
            Err(outcome) => outcome,
        };
        Report {
            applying,
            outcome,
            staged,
        }
    }

    /// Applies `request`, due at `due`, at `at` with `apply`, and records
    /// what became of it. The caller finishes a late event.
    #[inline]
    pub(super) fn apply_request(
        &mut self,
        request: Request,
        due: u64,
        at: u64,
        mut apply: impl Apply,
    ) -> Done {
        let standing = Standing::of(&request, due);
        let fires = request.fires();
        let Request {
            target,
            value,
            id,
            when,
            ..
        } = request;
        let payload = value.is_payload();
        let timed = when != When::Now;
        let report = self.apply(Applying { id, timed, at, due }, |outcomes| {
            apply(&target, standing, value, outcomes)
        });
        let latched = match when {
            When::Beat(_) => report.latched(),
            _ => None,
        };
        self.record(report, payload, latched);
        Done {
            target,
            outcome: report.outcome,
            finishes: report.outcome.finishes(fires),
        }
    }

    /// Says no outcome will come after those sent so far (see
    /// [`OutcomeSender::end`]). Allocation-, free- and lock-free.
    pub(crate) fn end(&self) {
        self.sender.end();
    }

    /// The single exit point: every request the drain takes leaves through
    /// here exactly once, applied, superseded or refused, and a payload it
    /// still carries is retired. Allocation-, free- and lock-free.
    pub(crate) fn settle(&mut self, request: Request, outcome: Outcome) {
        self.settle_on_beat(request, outcome, None);
    }

    /// [`Self::settle`] for a request timed in beats, with the sample it
    /// latched its clock on, if it did and then did not apply.
    pub(crate) fn settle_on_beat(
        &mut self,
        request: Request,
        outcome: Outcome,
        latched: Option<u64>,
    ) {
        let Request {
            value, id, when, ..
        } = request;
        let payload = value.is_payload();
        if let RequestValue::Payload(payload) | RequestValue::Edit(payload) = value {
            self.retirer.retire(payload);
        }
        self.send(id, payload, outcome, latched, when != When::Now);
    }

    /// Records the outcome of a request [`Self::apply`] reported on, whose
    /// value is disposed of, with the sample it latched its clock on, if it
    /// did and then did not apply. A staged write's waits for its flush.
    pub(super) fn record(&mut self, report: Report, payload: bool, latched: Option<u64>) {
        if report.staged {
            debug_assert!(!payload, "a payload is never staged");
            return;
        }
        let Applying { id, timed, .. } = report.applying;
        self.send(id, payload, report.outcome, latched, timed);
    }

    /// Releases a settled request's reservation and sends its outcome to
    /// the control side, in the room kept for timed requests' when `timed`.
    pub(super) fn send(
        &mut self,
        id: RequestId,
        payload: bool,
        outcome: Outcome,
        latched: Option<u64>,
        timed: bool,
    ) {
        if payload {
            self.reserved -= MAX_RETIRES_PER_REQUEST;
        }
        self.chains.settled(id, outcome);
        if timed {
            self.sender.send_timed(id, outcome, latched);
        } else {
            self.sender.send(id, outcome, latched);
        }
    }
}
