//! Taking requests off the queue, into where each waits (see
//! [`super`] for the rules).

use std::sync::atomic::Ordering;

use super::RequestDrain;
use crate::control_request::{
    expired, Conditions, ControlTarget, Outcome, Refusal, Request, RequestValue, Watches, When,
};
use crate::invention::graph::publication::{Disposition, Publication};
use crate::invention::graph::SignalGraph;

/// Where a request taken from the queue waits: in the pending store for its
/// sample, among the watches on its clock, or among the conditions.
#[derive(Clone, Copy)]
enum Landing {
    At(ControlTarget, u64),
    Watch(ControlTarget, usize),
    Condition(ControlTarget),
}

impl SignalGraph {
    /// Pops the queue into the pending store, in order, while the store has
    /// room and the retirer has room for a payload (see the module docs),
    /// taking at most `budget` requests. Stops at an edit: when
    /// `can_install`, it first applies every request now due, those timed
    /// in beats included, so those submitted before the edit act on the
    /// graph it replaces, then pops the edit and returns its publication
    /// for `drain_link` to install.
    /// Runs in `drain_link`. Allocation-, free- and lock-free.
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
        let drain = |graph: &mut Self, drain: &mut RequestDrain| {
            graph.drain_into(drain, installed, can_install, budget, bridge)
        };
        self.with_drain(drain).flatten()
    }

    /// [`Self::drain_requests`] on the drain, taken out of the graph.
    fn drain_into(
        &mut self,
        drain: &mut RequestDrain,
        installed: u64,
        can_install: bool,
        budget: &mut usize,
        bridge: Option<(u64, &Publication)>,
    ) -> Option<Box<Publication>> {
        drain.pending.outcomes.retirer.flush();
        drain.installed = installed;
        let now = self.current_sample;
        // Where a request lands: its target in the installed order and its
        // sample, or why it is refused: its module went away, or it could
        // only apply after its `expires` sample. A time already past keeps
        // its place in time order and applies late, at the first segment
        // start. A request for a generation not yet installed is held
        // whatever its expiry, and refused once due after the install
        // (`PendingStore::apply_due`). Until then it cannot know whether it
        // applies, so with a ttl it replaces nothing
        // (`PendingStore::insert_beside`), and a wall-clock time nothing can
        // place (no wall clock) stays queued until its generation installs
        // (`Ok(None)`), and is refused then. (An immediate edit is queued
        // ahead of every request for the generation it installs, so these
        // are held only once an edit can wait for its time.)
        //
        // A request timed in beats waits among the watches instead, on its
        // clock, in its target's generation (see `super::beats`); one timed
        // by a condition among the conditions, its sources in that
        // generation too (see `super::conditions`).
        let bridged = bridge.map(|(generation, _)| generation);
        let waits = |generation: u64| generation > installed || Some(generation) == bridged;
        let resolve = |graph: &Self, request: &Request| {
            let mut target = request.target;
            let at = match request.when {
                When::Beat(beat) => {
                    Watches::check(request)?;
                    // Its clock is in its target's generation, as the
                    // target is: an install maps both (`remap_requests`).
                    let clock = beat.clock as usize;
                    if target.generation > installed {
                        return Ok(Some(Landing::Watch(target, clock)));
                    }
                    if target.generation < installed && !waits(target.generation) {
                        return Err(Refusal::TargetGone);
                    }
                    if expired(request, now) {
                        return Err(Refusal::Expired);
                    }
                    return Ok(Some(Landing::Watch(target, clock)));
                }
                When::Now => Some(now),
                When::AtSample(sample) => Some(sample),
                // Resolved by the sender; counted from here only for a
                // request that never went through it.
                When::AfterSamples(samples) => Some(now.saturating_add(samples)),
                // Left for this thread when the clock was not yet anchored
                // at submission: it is now, unless there is no clock.
                When::AtTime(time) => graph.transport.sample_at(time),
                When::Condition(_) => {
                    Conditions::check(request)?;
                    if target.generation < installed && !waits(target.generation) {
                        return Err(Refusal::TargetGone);
                    }
                    if target.generation <= installed && expired(request, now) {
                        return Err(Refusal::Expired);
                    }
                    return Ok(Some(Landing::Condition(target)));
                }
            };
            if target.generation > installed {
                return Ok(at.map(|at| Landing::At(target, at)));
            }
            // Mapped through the bridge now, as `remap_drain` maps what is
            // already waiting, so it replaces a write it coalesces with
            // rather than needing room of its own.
            if Some(target.generation) == bridged {
                let follows_carry = !request.value.is_payload();
                let disposed = graph.dispose(
                    target.generation,
                    target.module_idx,
                    installed,
                    bridge,
                    follows_carry,
                );
                let Disposition::Apply(module_idx) = disposed else {
                    return Err(Refusal::TargetGone);
                };
                (target.generation, target.module_idx) = (installed, module_idx);
            }
            if target.generation < installed {
                // Defensive: a request queued behind an edit is never older
                // than the generation installed.
                return Err(Refusal::TargetGone);
            }
            target.generation = installed;
            let at = at.ok_or(Refusal::NoClock)?;
            if expired(request, at.max(now)) {
                return Err(Refusal::Expired);
            }
            Ok(Some(Landing::At(target, at)))
        };
        // An edit waiting behind a full store must not starve: the requests
        // ahead of it are taken, and those finding no room refused
        // (`Refusal::PendingFull`), so the first one installs this block,
        // or once the bridge they hold goes, the next.
        let unblocked = can_install || bridge.is_some();
        let edit_waiting = unblocked && drain.published.load(Ordering::Acquire) > installed;
        let mut edit = None;
        let mut bridging = false;
        loop {
            let head = drain.requests.peek(|head| {
                let replaces = head.target.generation <= installed || head.expires.is_none();
                (
                    // A timed one waits as any timed request does.
                    head.value.is_edit() && head.when == When::Now,
                    head.value.is_payload(),
                    (head.event, head.reserved),
                    replaces,
                    resolve(self, head),
                )
            });
            let Some((is_edit, payload, (event, reserved), replaces, landing)) = head else {
                break;
            };
            if is_edit {
                match can_install {
                    true => {
                        edit = drain.requests.pop();
                        drain.pending.outcomes.edit_installs();
                    }
                    false => drain.pending.outcomes.edit_held(now),
                }
                break;
            }
            if *budget == 0 {
                break;
            }
            // Unplaced and held: it waits in the queue, and in generation
            // order so does everything behind it.
            let Some(landing) = landing.transpose() else {
                break;
            };
            if payload && !drain.pending.outcomes.has_room_for_payload() {
                break;
            }
            // Back-pressure, except for a request that needs no room: one
            // refused (settled at once, so it never blocks what follows) or
            // one replacing a waiting request (last write wins even when
            // the store is saturated). A request held for a newer
            // generation still needs room.
            let (needs_room, full) = match landing {
                Ok(Landing::At(target, at)) => (
                    !(replaces && drain.pending.coalesces_with(&target, at, event)),
                    // A reserved one never waits: it takes a place (see
                    // `PendingStore::insert`).
                    drain.pending.is_full() && !reserved,
                ),
                // A watch may wait without end (a repeating grid, a far
                // beat, a stopped clock), so a full store refuses one of
                // the installed generation rather than hold the queue
                // behind it; one held for a newer generation waits, until
                // that install.
                Ok(Landing::Watch(target, _)) => (
                    target.generation > installed,
                    drain.watches.is_full(reserved),
                ),
                // A condition may never be met: as a watch.
                Ok(Landing::Condition(target)) => (
                    target.generation > installed,
                    drain.conditions.is_full(reserved),
                ),
                Err(_) => (false, false),
            };
            // A reserved request behind is as an edit.
            let pressing = edit_waiting || drain.reserved.waiting();
            if !drain.clockless && full && needs_room && !pressing {
                break;
            }
            let Some(mut request) = drain.requests.pop() else {
                break;
            };
            if reserved {
                drain.reserved.took();
            }
            *budget -= 1;
            bridging |= Some(request.target.generation) == bridged;
            drain.pending.outcomes.reserve(&request);
            match landing {
                Ok(Landing::At(target, at)) => {
                    request.target = target;
                    if replaces {
                        drain.pending.insert(request, at);
                    } else {
                        drain.pending.insert_beside(request, at);
                    }
                }
                Ok(Landing::Watch(target, clock)) => {
                    request.target = target;
                    let outcomes = &mut drain.pending.outcomes;
                    drain.watches.insert(request, clock, outcomes);
                }
                Ok(Landing::Condition(target)) => {
                    request.target = target;
                    let outcomes = &mut drain.pending.outcomes;
                    drain.conditions.insert(request, outcomes);
                }
                // A condition's settles through the table, releasing its
                // slot.
                Err(refusal) if matches!(request.when, When::Condition(_)) => {
                    let outcomes = &mut drain.pending.outcomes;
                    drain.conditions.settle(request, refusal.into(), outcomes);
                }
                Err(refusal) => drain
                    .pending
                    .outcomes
                    .settle(request, Outcome::Refused(refusal)),
            }
        }
        if bridging {
            self.remap_drain(drain, installed, bridge);
        }
        // One order: what was submitted before the edit acts on the graph
        // it replaces, at this same sample.
        edit.and_then(|edit| {
            debug_assert_eq!(edit.target.generation, installed, "edits install in order");
            // Beat-timed requests due now included; the segment start
            // after the install looks again for the next one.
            self.installing = Self::take_publication(drain, edit);
            let _ = self.apply_due(drain, now);
            self.installing.take()
        })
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
