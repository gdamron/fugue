//! The control writes a timed edit makes to modules it keeps (a batch's
//! writes, a reload's config changes), chained to its landing: each is a
//! request waiting on the edit applying, so it plays from the edit's
//! sample and never before, and is refused with it (`ChainBroken`) when
//! the edit is cancelled, refused or expires.
//!
//! An authored write to one of those controls while the edit waits is kept
//! over it ([`Publisher::keep_authored`]): a copy chained to the landing
//! too, and to the write applying, at the write's rank and queued after
//! the edit's own write, so it wins there and the author's value plays on.
//! Both apply at the landing sample, the copy last, so the edit's own
//! write to that one control never sounds when the copy reaches the audio
//! thread before the landing; held back past it, the copy plays as soon as
//! it does. The copy replaces any copy before it as it reaches the audio
//! thread, so a drag holds one slot however long, and a write that loses at
//! its own sample breaks its copy, so the edit's own write then plays, as
//! it would were nothing kept. The copy carries the write's intent and ttl:
//! its hold is the author's own, and it expires as the write would.
//!
//! A timed write takes no part in that (see `publish::timed_write`), so a
//! write the edit makes to a number or a switch is recorded again as it
//! applies: the document then ends, as playback does, on whichever of the
//! two applied later, however close their samples.

use indexmap::IndexMap;

use super::{Authoring, LiveGraph, PendingLog, PendingWrite, Publisher};
use crate::control_request::{
    Condition, Predicate, Request, RequestId, RequestValue, RtValue, When, CONDITION_CAPACITY,
};
use crate::invention::declared::{DeclaredSurface, Resolved};
use crate::invention::runtime::{ControlSurfaceInstance, GraphCommandError};
use crate::ControlValue;

/// A survivor's write, resolved and ready to chain to an edit.
pub(super) struct Chained {
    module_id: String,
    key: String,
    request: Request,
    raw: RtValue,
    shown: Option<(String, ControlValue)>,
    /// Recorded as it applies, after the edit's document.
    authored: Option<Authoring>,
}

impl LiveGraph {
    /// Resolves `writes` (module, control, value) under `publisher`, before
    /// the edit is queued. Refused, so that nothing is queued, when a
    /// module keeps its controls outside the request queue (an
    /// undeclared control), a value does not fit its control, or fewer
    /// requests can wait on conditions than there are writes.
    pub(super) fn resolve_chain(
        &self,
        publisher: &Publisher,
        writes: &[(String, String, ControlValue)],
    ) -> Result<Vec<Chained>, GraphCommandError> {
        if writes.is_empty() {
            return Ok(Vec::new());
        }
        let free = CONDITION_CAPACITY.saturating_sub(self.requests.watch_slots().taken());
        check_chain_room(writes.len(), free)?;
        let surfaces = self.control_surfaces.lock().unwrap();
        let resolve = |written: &(String, String, ControlValue)| {
            let write = resolve_kept(&surfaces, written)?;
            let (module_id, key, value) = written;
            let target = publisher.control_target(module_id, write.index)?;
            let mut request = Request::new(target, RequestValue::Value(write.raw));
            request.event = write.event;
            Ok(Chained {
                module_id: module_id.clone(),
                key: key.clone(),
                request,
                raw: write.raw,
                shown: write.shown,
                authored: recorded(value, write.event),
            })
        };
        writes.iter().map(resolve).collect()
    }

    /// Submits `chain`, each waiting on edit `edit` applying, before the
    /// edit itself is queued (see [`Publisher::publish_timed`]), so the
    /// audio thread has every write waiting when the edit lands; reads list
    /// each pending meanwhile. Refused with nothing queued (`QueueFull`)
    /// when the queue has no room for them all and the edit after them.
    /// Returns what each write is to, for [`Publisher::chain_timed`], and
    /// whether one was queued short of the chain: never while submissions
    /// are serialized, as they are under the publisher, but if so the edit
    /// is to be cancelled, so the writes queued are refused with it.
    pub(super) fn submit_chain(
        &self,
        pending: &mut PendingLog,
        edit: RequestId,
        chain: Vec<Chained>,
    ) -> Result<(Vec<(String, String)>, bool), GraphCommandError> {
        // The writes' sender leaves a slot past them for the edit's.
        if !self.requests.has_room_for(chain.len() as u64) {
            return Err(GraphCommandError::QueueFull);
        }
        let condition = Condition::all(&[Predicate::Applied(edit)]).expect("one part");
        let mut chained = Vec::with_capacity(chain.len());
        for write in chain {
            let Chained {
                module_id,
                key,
                mut request,
                raw,
                shown,
                authored,
            } = write;
            request.when = When::Condition(condition);
            let (source, when, ttl) = (request.source, request.when, request.ttl);
            let Ok(id) = self.requests.submit(request) else {
                return Ok((chained, true));
            };
            if let Some((shown_key, value)) = shown {
                let write = PendingWrite {
                    module_id: module_id.clone(),
                    key: shown_key,
                    value,
                    raw: Some(raw),
                    beat: None,
                    source,
                    when,
                    expires: self.requests.expires_by(ttl),
                    authored,
                    announced: false,
                    awaited: false,
                };
                pending.submitted(id, write);
            }
            chained.push((module_id, key));
        }
        Ok((chained, false))
    }
}

/// Refuses a timed edit making `writes` control writes to modules it keeps
/// when only `free` more requests can wait.
pub(super) fn check_chain_room(writes: usize, free: usize) -> Result<(), GraphCommandError> {
    if writes <= free {
        return Ok(());
    }
    Err(GraphCommandError::ControlError(format!(
        "A timed edit makes its {writes} control writes to modules it keeps as it lands, \
         and only {free} more requests can wait now: try again once some apply"
    )))
}

/// Resolves a timed edit's write (module, control, value) to a module it
/// keeps. Refused when the module is not among `surfaces` or keeps its
/// controls outside the request queue, or the value does not fit.
pub(super) fn resolve_kept(
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
    (module_id, key, value): &(String, String, ControlValue),
) -> Result<Resolved, GraphCommandError> {
    let control = GraphCommandError::ControlError;
    let surface = (surfaces.get(module_id))
        .ok_or_else(|| GraphCommandError::UnknownModule(module_id.clone()))?;
    let declared = surface
        .as_any()
        .and_then(|any| any.downcast_ref::<DeclaredSurface>())
        .ok_or_else(|| {
            control(format!(
                "A timed edit cannot write {module_id}.{key} as it lands: {module_id}'s \
                 controls cannot be timed yet. Write it untimed, or rebuild {module_id} \
                 in the edit"
            ))
        })?;
    declared
        .resolve_write(key, value)
        .map_err(|error| control(format!("{module_id}.{key}: {error}")))
}

/// What a chained write of `value` records as it applies: the value as
/// the edit names it (a number, a switch or a choice), never an event.
fn recorded(value: &ControlValue, event: bool) -> Option<Authoring> {
    (!event).then(|| Authoring {
        value: value.clone(),
        origin: None,
        safe: None,
        then: Vec::new(),
        timed: true,
        chained: true,
    })
}
