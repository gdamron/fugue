//! Taking requests off the queue, each to where it waits for its time.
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
//!   then installs this block, or, behind a bridge, once the bridge goes:
//!   no more control requests than the block's budget can be queued in
//!   front of it. One behind it may wait a block once the budget is spent.
//!   So with a reserved request waiting (`ReservedQueued`): what is ahead
//!   of it is taken, and refused when there is no room.
//!
//! A request timed in beats or by a condition may wait without end (a beat
//! far off, a clock stopped, a condition never met): one of the installed
//! generation finding no room is refused rather than left at the head of
//! the queue, so it never blocks what follows, edits included. One held for
//! a newer generation needs room, as in the store. A reserved one may also
//! take a few places no other may (`WAITING_RESERVE`).
//!
//! A clockless drain (a `NullBackend`'s) applies no back-pressure: what
//! fills its store waits for samples that never come, so nothing would ever
//! free the room. Every request it pops is placed or, when there is no room
//! for it, refused. Its blocks take up every edit queued before them (see
//! `publish::Settler`).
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
//! (see `Publisher::link`), so room runs out only while retirements wait
//! for the reclaimer, which drains on a control thread every few tens of
//! ms. An edit behind a payload therefore waits for the reclaimer, never
//! for a request's sample, and cannot deadlock.

use std::sync::atomic::Ordering;

use super::RequestDrain;
use crate::control_request::{
    expired, Conditions, ControlTarget, Outcome, Refusal, Request, RequestValue, Watches, When,
};
use crate::invention::graph::publication::{Disposition, Publication};
use crate::invention::graph::SignalGraph;

/// Where a request at the head of the queue goes once taken.
#[derive(Clone, Copy)]
enum Landing {
    /// Into the pending store, for its sample.
    At(ControlTarget, u64),
    /// Among the watches, on the clock at this module index.
    Watch(ControlTarget, usize),
    /// Among the conditions.
    Condition(ControlTarget),
    /// Nowhere: it settles as refused.
    Refused(Refusal),
}

/// The request at the head of the queue, as far as taking it goes.
struct Head {
    /// An immediate edit. A timed one waits as any timed request does.
    is_edit: bool,
    is_payload: bool,
    event: bool,
    reserved: bool,
    /// Whether it may replace a waiting request it coalesces with: not one
    /// that may yet expire before its generation installs.
    replaces: bool,
    /// Where it goes, or `None` while nothing can tell: it stays queued.
    landing: Option<Landing>,
}

/// What the graph has installed as the drain takes requests.
#[derive(Clone, Copy)]
struct Installed<'a> {
    now: u64,
    generation: u64,
    /// A timed edit's retired publication, with the generation it maps
    /// from (see `publication::landing`).
    bridge: Option<(u64, &'a Publication)>,
}

impl Installed<'_> {
    /// Whether `generation` is the one the bridge maps from.
    fn bridges(&self, generation: u64) -> bool {
        self.bridge.is_some_and(|(from, _)| from == generation)
    }

    /// Refuses a request that waits on something other than its sample when
    /// its target is gone or its time has run out. One for a generation not
    /// yet installed passes: it is weighed once that installs.
    fn admits_waiting(&self, request: &Request) -> Result<(), Refusal> {
        let generation = request.target.generation;
        if generation > self.generation {
            return Ok(());
        }
        if generation < self.generation && !self.bridges(generation) {
            return Err(Refusal::TargetGone);
        }
        match expired(request, self.now) {
            true => Err(Refusal::Expired),
            false => Ok(()),
        }
    }
}

impl SignalGraph {
    /// Pops the queue into the pending store, in order, while there is room
    /// (see the module docs), taking at most `budget` requests. Stops at an
    /// edit: when `can_install`, it first applies every request now due,
    /// those timed in beats included, so those submitted before the edit act
    /// on the graph it replaces, then returns the edit's publication for
    /// `drain_link` to install. Allocation-, free- and lock-free.
    ///
    /// A `bridge` (with the generation it maps from) is a timed edit's
    /// retired publication (see `publication::landing`): requests tagged
    /// with that generation are mapped through it, those timed in samples
    /// as they are taken, watches and conditions before anything is
    /// applied.
    pub(in crate::invention::graph) fn drain_requests(
        &mut self,
        installed: u64,
        can_install: bool,
        budget: &mut usize,
        bridge: Option<(u64, &Publication)>,
    ) -> Option<Box<Publication>> {
        let installed = Installed {
            now: self.current_sample,
            generation: installed,
            bridge,
        };
        self.with_drain(|graph, drain| {
            drain.pending.outcomes.retirer.flush();
            drain.installed = installed.generation;
            let edit = graph.take_requests(drain, installed, can_install, budget)?;
            debug_assert_eq!(
                edit.target.generation, installed.generation,
                "edits install in order"
            );
            // What was submitted before the edit acts on the graph it
            // replaces, at this same sample. The segment start after the
            // install looks again for the next one due.
            graph.installing = Self::take_publication(drain, edit);
            let _ = graph.apply_due(drain, installed.now);
            graph.installing.take()
        })
        .flatten()
    }

    /// Takes requests off the queue to where each waits, up to an edit,
    /// which it returns when `can_install`.
    fn take_requests(
        &self,
        drain: &mut RequestDrain,
        installed: Installed,
        can_install: bool,
        budget: &mut usize,
    ) -> Option<Request> {
        // Behind a bridge it installs once that goes, so what is ahead of
        // it is taken now too.
        let unblocked = can_install || installed.bridge.is_some();
        let edit_waiting =
            unblocked && drain.published.load(Ordering::Acquire) > installed.generation;
        let mut edit = None;
        let mut bridged = false;
        while let Some(head) = drain.requests.peek(|head| self.head(head, installed)) {
            if head.is_edit {
                if can_install {
                    edit = drain.requests.pop();
                    drain.pending.outcomes.edit_installs();
                } else {
                    drain.pending.outcomes.edit_held(installed.now);
                }
                break;
            }
            if *budget == 0 {
                break;
            }
            let Some(landing) = head.landing else {
                break;
            };
            if head.is_payload && !drain.pending.outcomes.has_room_for_payload() {
                break;
            }
            let pressing = edit_waiting || drain.reserved.waiting();
            if !drain.clockless
                && !pressing
                && drain.lacks_room(&head, landing, installed.generation)
            {
                break;
            }
            let Some(request) = drain.requests.pop() else {
                break;
            };
            if head.reserved {
                drain.reserved.took();
            }
            *budget -= 1;
            bridged |= installed.bridges(request.target.generation);
            drain.place(request, landing, head.replaces);
        }
        if bridged {
            self.remap_drain(drain, installed.generation, installed.bridge);
        }
        edit
    }

    fn head(&self, request: &Request, installed: Installed) -> Head {
        Head {
            is_edit: request.value.is_edit() && request.when == When::Now,
            is_payload: request.value.is_payload(),
            event: request.event,
            reserved: request.reserved,
            replaces: request.target.generation <= installed.generation
                || request.expires.is_none(),
            landing: self
                .landing(request, installed)
                .unwrap_or_else(|refusal| Some(Landing::Refused(refusal))),
        }
    }

    /// Where `request` lands: its target in the installed order and what it
    /// waits for, or why it is refused.
    ///
    /// A time already past keeps its place in time order and applies late,
    /// at the first segment start. A request for a generation not yet
    /// installed is held whatever its expiry, and refused once due after the
    /// install (`PendingStore::apply_due`); a wall-clock time nothing can
    /// place yet (no wall clock) is `None`, and refused once that generation
    /// installs.
    fn landing(&self, request: &Request, installed: Installed) -> Result<Option<Landing>, Refusal> {
        let mut target = request.target;
        let at = match request.when {
            When::Beat(beat) => {
                Watches::check(request)?;
                installed.admits_waiting(request)?;
                // Its clock is in its target's generation, as the target
                // is: an install maps both (`remap_requests`).
                return Ok(Some(Landing::Watch(target, beat.clock as usize)));
            }
            When::Condition(_) => {
                Conditions::check(request)?;
                installed.admits_waiting(request)?;
                return Ok(Some(Landing::Condition(target)));
            }
            When::Now => Some(installed.now),
            When::AtSample(sample) => Some(sample),
            // Resolved by the sender; counted from here only for a
            // request that never went through it.
            When::AfterSamples(samples) => Some(installed.now.saturating_add(samples)),
            // Left for this thread when the clock was not yet anchored
            // at submission: it is now, unless there is no clock.
            When::AtTime(time) => self.transport.sample_at(time),
        };
        if target.generation > installed.generation {
            return Ok(at.map(|at| Landing::At(target, at)));
        }
        // Mapped through the bridge now, as `remap_drain` maps what is
        // already waiting, so it replaces a write it coalesces with
        // rather than needing room of its own.
        if installed.bridges(target.generation) {
            let disposed = self.dispose(
                target.generation,
                target.module_idx,
                installed.generation,
                installed.bridge,
                !request.value.is_payload(),
            );
            let Disposition::Apply(module_idx) = disposed else {
                return Err(Refusal::TargetGone);
            };
            (target.generation, target.module_idx) = (installed.generation, module_idx);
        }
        if target.generation < installed.generation {
            // Defensive: a request queued behind an edit is never older
            // than the generation installed.
            return Err(Refusal::TargetGone);
        }
        let at = at.ok_or(Refusal::NoClock)?;
        if expired(request, at.max(installed.now)) {
            return Err(Refusal::Expired);
        }
        Ok(Some(Landing::At(target, at)))
    }

    /// The publication an edit carries. An edit only ever carries one; any
    /// other payload is retired rather than dropped here.
    fn take_publication(drain: &mut RequestDrain, edit: Request) -> Option<Box<Publication>> {
        let RequestValue::Edit(payload) = edit.value else {
            unreachable!("popped as an edit");
        };
        match payload.take_owned::<Publication>() {
            Ok(publication) => Some(publication),
            Err(other) => {
                debug_assert!(false, "an edit carried something other than a publication");
                drain.pending.outcomes.retirer.retire(other);
                None
            }
        }
    }
}

impl RequestDrain {
    /// Whether `head` must stay queued until where it lands has room.
    fn lacks_room(&self, head: &Head, landing: Landing, installed: u64) -> bool {
        match landing {
            // A reserved one takes a place (see `PendingStore::insert`).
            Landing::At(target, at) => {
                !head.reserved
                    && self.pending.is_full()
                    && !(head.replaces && self.pending.coalesces_with(&target, at, head.event))
            }
            Landing::Watch(target, _) => {
                target.generation > installed && self.watches.is_full(head.reserved)
            }
            Landing::Condition(target) => {
                target.generation > installed && self.conditions.is_full(head.reserved)
            }
            Landing::Refused(_) => false,
        }
    }

    /// Puts `request`, just taken, where it lands, or settles it refused.
    /// One that does not `replace` what it coalesces with waits beside it.
    fn place(&mut self, mut request: Request, landing: Landing, replaces: bool) {
        self.pending.outcomes.reserve(&request);
        match landing {
            Landing::At(target, at) => {
                request.target = target;
                if replaces {
                    self.pending.insert(request, at);
                } else {
                    self.pending.insert_beside(request, at);
                }
            }
            Landing::Watch(target, clock) => {
                request.target = target;
                let outcomes = &mut self.pending.outcomes;
                self.watches.insert(request, clock, outcomes);
            }
            Landing::Condition(target) => {
                request.target = target;
                let outcomes = &mut self.pending.outcomes;
                self.conditions.insert(request, outcomes);
            }
            // A condition's settles through the table, releasing its slot.
            Landing::Refused(refusal) if matches!(request.when, When::Condition(_)) => {
                let outcomes = &mut self.pending.outcomes;
                self.conditions.settle(request, refusal.into(), outcomes);
            }
            Landing::Refused(refusal) => {
                let outcomes = &mut self.pending.outcomes;
                outcomes.settle(request, Outcome::Refused(refusal));
            }
        }
    }
}
