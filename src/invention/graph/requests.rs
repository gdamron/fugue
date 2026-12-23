//! Control requests on the audio thread: intake, generation mapping, and
//! applying each one exactly at its sample.
//!
//! # One order with edits
//!
//! Structural edits ride the same queue: `Publisher::publish` submits the
//! prepared publication as a [`RequestValue::Edit`], `when = Now`. A
//! control thread resolves a request's target against the publisher's
//! mirror (see `Publisher::control_target`) and submits it while still
//! holding the publisher lock, as every edit is submitted. So the queue
//! holds requests and edits in submit order, which is generation order:
//! every request tagged with generation `g` is in front of the edit that
//! publishes `g + 1`, and every one behind it is tagged `g + 1`. The edit's
//! push releases, and the drain's pop acquires, everything queued before
//! it, input writes included. (A producer on the audio thread, such as
//! automation later, cannot take that lock; it must insert into the pending
//! store directly instead.)
//!
//! The drain pops in that order. At an edit at the head it applies every
//! request already due, those timed in beats included (so those submitted
//! before the edit act on the graph it replaces), pops the edit and hands
//! its publication to `drain_link`, which installs it, maps every pending
//! request and every watch (its target and its clock) through it exactly as
//! an input write is mapped (see `SignalGraph::dispose`: onto its module's
//! new index, or refused with [`Refusal::TargetGone`] when the module was
//! removed or rebuilt), retires it, and drains on. Several edits can
//! install in one block, in order. While the link holds a retirement (its
//! retire ring was full), the edit stays at the head and everything behind
//! it waits in the queue; no request is ever tagged with a generation the
//! drain has not installed, so none is held for one.
//!
//! An immediate edit sends no outcome: its acknowledgement is its commit,
//! which no audio-side condition can undo.
//!
//! A timed edit (any other `when`) is popped as a request is, waits where
//! one with its `when` waits, and is installed at the segment start it
//! applies at (see `publication::landing`), so it has an outcome. Until it
//! lands, requests are tagged with the generation it replaces; those taken
//! after it lands are mapped through the publication it retired.
//!
//! # Back-pressure, and edits never starve
//!
//! A request is popped only while the store has room, or while the request
//! at the head replaces a waiting one (same target and sample, and not an
//! event: it needs no room, and last write wins) or is refused (its module
//! gone or its ttl run out: settled at once, it needs no room either);
//! otherwise it and everything behind it stay queued, and producers get a
//! synchronous `QueueFull` once the queue fills. Two things keep that from
//! shutting out an edit, or a reserved request (`Request::reserved`, a
//! note off), which ends something sounding:
//!
//! - control requests may fill only part of the queue
//!   (`RequestSender::reserving`), leaving the rest for edits, so an edit
//!   always finds a slot while installs keep up, and edits leave a few
//!   (`RESERVED_ROOM`) for a reserved request, which may take any; in a
//!   full store a reserved request takes the place of the latest-due
//!   request that is not, refused instead;
//! - while an edit waits behind a full store and could install (the
//!   publisher's `published` generation is ahead of the installed one), the
//!   requests in front of it are popped anyway and those finding no room
//!   settled as refused ([`Refusal::PendingFull`]). The first edit waiting
//!   then installs this block: no more control requests than the block's
//!   budget can be queued in front of it. One behind it may wait a block
//!   once the budget is spent; a payload without retire room stops intake
//!   ahead of any edit (below). So with a reserved request waiting
//!   (`ReservedQueued`): what is ahead of it is taken, and refused when
//!   there is no room, rather than leave it stuck behind.
//!
//! A request timed in beats needs room among the watches, which may never
//! free (a beat far off, a clock stopped): one of the installed generation
//! finding them full is refused (`Refusal::PendingFull`) rather than left
//! at the head of the queue, so it never blocks what follows, edits
//! included. One held for a newer generation needs room, as in the store.
//! A reserved request (a note off) timed in beats or by a condition may
//! also take a few places no other may (`WAITING_RESERVE`), so others
//! waiting, which may never apply, do not shut it out.
//!
//! A clockless drain (a `NullBackend`'s) applies no back-pressure: what
//! fills its store (or its watches) waits for samples that never come,
//! so nothing would ever free the room. Every request it pops is placed
//! or, when there is no room for it, refused (`Refusal::PendingFull`):
//! none is left queued for want of room. Its blocks take up every edit
//! queued before them (see `publish::Settler`).
//!
//! # Retire room: payloads stop the intake
//!
//! The drain flushes its retirer at every block start, and takes a request
//! carrying a payload only while the retirer has room for it on top of
//! every pending payload's reservation (see
//! [`Outcomes`](crate::control_request::Outcomes)). Without room it stops
//! popping: the request and everything behind it, edits included, stay
//! queued, in order, and the next block retries once a control thread has
//! drained the retire queue.
//!
//! The retirer is sized to cover every pending request and a full queue
//! (see `Publisher::link`), so reservations alone never exhaust it: room
//! runs out only while retirements wait for the reclaimer, which drains on
//! a control thread every few tens of ms. An edit behind a payload
//! therefore waits for the reclaimer, never for a request's sample, and
//! cannot deadlock.
//!
//! # Tiers
//!
//! Every request applies through [`SignalGraph::apply_ranked`]: one losing
//! to a higher-ranked write due at or after its own due sample is settled
//! [`Outcome::Overridden`] (a higher tier) or [`Outcome::Superseded`] (its
//! own tier, higher priority) and changes nothing, and one that applies
//! holds its control against lower tiers (see
//! `crate::control_request::hold`). The holds live in each module's cells,
//! so they follow the instance through an install: a surviving module
//! keeps them, a rebuilt or added one starts free, and a removed one's go
//! with it. A request submitted before an edit and due at its sample holds
//! the instance the edit replaces, so one submitted after it, on a rebuilt
//! module, is not held off by it. A reload's control changes on a
//! surviving module are a user's writes, and hold as any does.
//!
//! A ramp in beats runs on only while its control's hold is its own, so
//! any write taking the control ends it, and one applying at the same
//! sample and rank ends it directly (see `control_request::ramps`): automation's next
//! event replaces it.
//!
//! # Sample accuracy by splitting the block
//!
//! `process_block` runs a block as segments bounded by the due times of
//! pending requests: at each segment start it applies every due request,
//! then processes up to the next due time. Every module so gets sample
//! accuracy without handling an offset itself, and a module's apply stays a
//! plain setter. The number of segments is bounded by distinct
//! due times in the block, which coalescing and the bounded store bound. A
//! block with nothing due is one segment, exactly as before.
//!
//! [`RequestValue::Edit`]: crate::control_request::RequestValue::Edit
//! [`Refusal::TargetGone`]: crate::control_request::Refusal::TargetGone
//! [`Refusal::PendingFull`]: crate::control_request::Refusal::PendingFull
//! [`Outcome::Overridden`]: crate::control_request::Outcome::Overridden
//! [`Outcome::Superseded`]: crate::control_request::Outcome::Superseded

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::publication::{Disposition, Publication};
use super::SignalGraph;
use crate::control_request::{
    Conditions, OutcomeSender, PendingStore, QueueConsumer, Request, ReservedQueued, WatchSlots,
    Watches, CONDITION_CAPACITY, CONDITION_ROOM, WAITING_RESERVE,
};
use crate::payload::Retirer;

mod apply;
mod due;
mod intake;
#[cfg(test)]
mod test_support;

#[cfg(test)]
pub(crate) use test_support::{link_requests, offline_requests, RequestHook};

/// The audio thread's end of a live graph's request channel.
pub(crate) struct RequestDrain {
    requests: QueueConsumer<Request>,
    /// Control requests taken per block at most: as many as the queue lets
    /// control threads queue, so one block settles at most a full store and
    /// a full queue. Edits do not count against it.
    pub(super) pop_limit: usize,
    pub(crate) pending: PendingStore,
    /// Requests timed in beats, and the ramps they start (see
    /// [`super::beats`]).
    pub(crate) watches: Watches,
    /// Requests timed by a condition (see [`super::conditions`]).
    pub(crate) conditions: Conditions,
    /// The installed publication's generation, as of the last drain.
    pub(super) installed: u64,
    /// No time passes (a `NullBackend`): a request that finds the store
    /// full is refused (`Refusal::PendingFull`) rather than left queued,
    /// since what fills the store waits for samples that never come.
    pub(crate) clockless: bool,
    /// The newest generation the publisher has queued an edit for. Newer
    /// than `installed` means an edit is waiting in the queue, so requests
    /// ahead of it are taken even into a full store (see the module docs).
    ///
    /// The publisher stores it with `Release` once everything tagged with
    /// the generation before is queued, and every load here is `Acquire`.
    /// Seeing generation `g` therefore guarantees everything queued before
    /// the store is visible, which for an edit applied at once includes the
    /// edit itself: the drain takes requests in front of a waiting edit only
    /// when the edit is there to peek. (A timed edit's generation is stored
    /// once the audio thread has landed it, so none is left waiting.)
    /// [`Self::adopted`] relies on the same guarantee to release the bridge
    /// (see `publication::landing`). A stale value only holds back one more
    /// block.
    published: Arc<AtomicU64>,
    /// Reserved requests queued and taken: one waiting is taken even into
    /// a full store, as an edit is.
    reserved: Arc<ReservedQueued>,
    /// Run as the drain is dropped, before its queue: closes the link to
    /// further submissions (see `Publisher::close`).
    pub(crate) on_drop: Option<Box<dyn FnOnce() + Send>>,
}

impl RequestDrain {
    /// Allocates the pending store: call it on a control thread. The queue
    /// must hold at most `pop_limit` control requests; `retirer` takes every payload
    /// the audio side does not keep, and `outcomes` reports every request.
    /// `slots` are the request channel's ([`RequestSender::watch_slots`]):
    /// the conditions release theirs as they settle; so is `reserved`.
    ///
    /// [`RequestSender::watch_slots`]: crate::control_request::RequestSender::watch_slots
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        requests: QueueConsumer<Request>,
        pop_limit: usize,
        pending: usize,
        watches: usize,
        retirer: Retirer,
        outcomes: OutcomeSender,
        published: Arc<AtomicU64>,
        slots: Arc<WatchSlots>,
        reserved: Arc<ReservedQueued>,
    ) -> Self {
        let mut store = PendingStore::new(pending, retirer, outcomes);
        // A condition waiting on a request submitted before it starts
        // waiting once it is taken: before then, every request ahead of it
        // in the queue can settle, those taken behind it in the same block,
        // and every one waiting, reserved ones included.
        let queue = requests.capacity() as usize;
        let waiting = pending + watches + WAITING_RESERVE + CONDITION_ROOM;
        store.remember(queue + pop_limit + waiting);
        Self {
            requests,
            pop_limit,
            pending: store,
            watches: Watches::new(watches),
            conditions: Conditions::new(CONDITION_CAPACITY, slots),
            installed: 0,
            clockless: false,
            published,
            reserved,
            on_drop: None,
        }
    }
}

impl RequestDrain {
    /// Whether the publisher has adopted generation `generation`: queued
    /// nothing tagged older since. Acquires the publisher's store, so every
    /// request and input write queued before it is visible.
    pub(super) fn adopted(&self, generation: u64) -> bool {
        self.published.load(Ordering::Acquire) >= generation
    }

    /// The publisher's count of what it has queued and adopted, for tests
    /// that link a graph by hand.
    #[cfg(test)]
    pub(crate) fn published(&self) -> &Arc<AtomicU64> {
        &self.published
    }

    /// Closes the queue to every later submission, and says no outcome
    /// will come after those sent so far, so the control side settles
    /// what still waits (see `super::unwind`).
    pub(super) fn close(&self) {
        self.requests.close();
        self.pending.outcomes.end();
    }

    /// Whether nothing tagged `generation` or older waits in the queue, or
    /// on the control side for room: a request held there (see
    /// `control_request::backlog`) may be tagged that old, and is queued
    /// later, ahead of anything newer. Tags never decrease along the
    /// queue, so then the head tells. What is held is read first: it
    /// moves on only once what was held is queued. Only what is held that
    /// old keeps the bridge: newer requests held behind an edit wait for
    /// its install, which the bridge would block.
    pub(super) fn drained_through(&mut self, generation: u64) -> bool {
        if self.reserved.held_through(generation) {
            return false;
        }
        let head = self.requests.peek(|head| head.target.generation);
        head.is_none_or(|head| head > generation)
    }
}

impl Drop for RequestDrain {
    /// Dropped with the graph, on a control thread once the audio has
    /// stopped; the queue then drops whatever is left in it. A render that
    /// panics puts the drain back in the graph (see `super::unwind`), so
    /// it is not dropped while unwinding unless the graph is: then, on
    /// the rendering thread and maybe under the publisher (a settle), it
    /// neither locks nor frees, and leaks the hook.
    fn drop(&mut self) {
        let Some(close) = self.on_drop.take() else {
            return;
        };
        if std::thread::panicking() {
            std::mem::forget(close);
            return;
        }
        close();
    }
}

impl SignalGraph {
    /// Maps every pending request resolved against the generation the
    /// install just retired (`retired`, with that generation) onto the
    /// `installed` order, or refuses it (`Refusal::TargetGone`) when its
    /// module was removed or rebuilt. Allocation-, free- and lock-free.
    pub(super) fn remap_requests(&mut self, installed: u64, retired: Option<(u64, &Publication)>) {
        self.with_drain(|graph, drain| graph.remap_drain(drain, installed, retired));
    }

    /// [`Self::remap_requests`] on a drain taken out of the graph.
    fn remap_drain(
        &self,
        drain: &mut RequestDrain,
        installed: u64,
        retired: Option<(u64, &Publication)>,
    ) {
        drain.installed = installed;
        let now = self.current_sample;
        let map = |graph: &Self, generation, module_idx, follows_carry| match graph.dispose(
            generation,
            module_idx,
            installed,
            retired,
            follows_carry,
        ) {
            Disposition::Apply(new) => Some(new),
            Disposition::Hold | Disposition::Drop => None,
        };
        drain.pending.remap(installed, now, |target, payload| {
            map(self, target.generation, target.module_idx, !payload)
        });
        // A watch's clock maps with its target: a clock removed or rebuilt
        // refuses it (`Refusal::TimelineGone`).
        let outcomes = &mut drain.pending.outcomes;
        drain
            .watches
            .remap(installed, outcomes, |generation, module_idx, payload| {
                map(self, generation, module_idx, !payload)
            });
        // A condition's sources map with its target: one removed or rebuilt
        // refuses it (`Refusal::SourceGone`).
        drain
            .conditions
            .remap(installed, outcomes, |generation, module_idx| {
                map(self, generation, module_idx, true)
            });
    }
}
