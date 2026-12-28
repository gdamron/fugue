//! The control writes a timed edit makes to modules it keeps (a batch's
//! writes, a reload's config changes), chained to its landing, and the
//! authored writes kept over them. The rules here are a live graph's and an
//! offline render's alike; each locks and submits in its own place
//! ([`Publisher`] and the rest of this file, `offline_chain`).
//!
//! **Chained.** Each of the edit's writes is a request waiting on the edit
//! applying, so it plays from the edit's sample and never before, and is
//! refused with it (`ChainBroken`) when the edit is cancelled, refused or
//! expires. They are queued ahead of the edit, so the audio thread has them
//! waiting however soon it lands.
//!
//! **Kept.** An authored write to one of those controls while the edit
//! waits is kept over it by a copy chained to the landing too, at the
//! write's rank and queued after the edit's own write: both apply at the
//! landing sample, the copy last, so the author's value plays on. The copy
//! carries the write's intent and ttl: its hold is the author's own, and it
//! expires as the write would. A live copy waits on the write applying as
//! well, so a write that loses at its own sample breaks its copy and the
//! edit's own write plays. It replaces any copy before it as it reaches the
//! audio thread, so a drag holds one slot however long. One held back past
//! the landing plays as soon as it arrives.
//!
//! **Cancelled.** An authored write the edit would undo, and that is not
//! kept over it, cancels it (see [`touches`]).
//!
//! A timed write takes no part in that (see `publish::timed_write`), so a
//! write the edit makes to a number or a switch is recorded again as it
//! applies: the document then ends, as playback does, on whichever of the
//! two applied later, however close their samples.

use indexmap::IndexMap;

use super::{Authoring, LiveGraph, PendingLog, PendingWrite, Publisher, Touched};
use crate::control_request::{
    Condition, ControlIndex, ControlTarget, Intent, Predicate, Request, RequestId, RequestValue,
    RtValue, Source, When, CONDITION_CAPACITY,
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
            let target = |id: &str, control| publisher.control_target(id, control);
            let (request, write) = resolve_chained(&surfaces, target, written)?;
            let (module_id, key, value) = written;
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
        let when = lands_with(edit);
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
            request.when = when;
            let (source, ttl) = (request.source, request.ttl);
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
/// keeps, into the request to chain, at the `target` the graph playing has
/// for its control. Refused when the module is not among `surfaces` or
/// keeps its controls outside the request queue, or the value does not fit.
pub(super) fn resolve_chained(
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
    target: impl FnOnce(&str, ControlIndex) -> Result<ControlTarget, GraphCommandError>,
    (module_id, key, value): &(String, String, ControlValue),
) -> Result<(Request, Resolved), GraphCommandError> {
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
    let write = declared
        .resolve_write(key, value)
        .map_err(|error| control(format!("{module_id}.{key}: {error}")))?;
    let target = target(module_id, write.index)?;
    let mut request = Request::new(target, RequestValue::Value(write.raw));
    request.event = write.event;
    Ok((request, write))
}

/// When a write chained to timed edit `edit` applies.
pub(super) fn lands_with(edit: RequestId) -> When {
    When::Condition(Condition::all(&[Predicate::Applied(edit)]).expect("one part"))
}

/// Whether `controls` (module, control) lists control `key` of `module_id`.
pub(super) fn lists(controls: &[(String, String)], (module_id, key): (&str, &str)) -> bool {
    (controls.iter()).any(|(module, control)| module == module_id && control == key)
}

/// How an authored write to a control a timed edit writes as it lands
/// survives the edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Meets {
    /// The edit landed: the write applies after the edit's own.
    Follows,
    /// The edit waits: the write is kept over the edit's by a copy.
    Keeps,
}

/// How an authored write meets a timed edit whose fate is `landed`, `None`
/// while it waits, and which writes the same control when `chains`. `None`
/// when it survives in neither way: the edit will never land, or does not
/// write the control.
pub(super) fn meets(landed: Option<bool>, chains: bool) -> Option<Meets> {
    match landed {
        Some(true) => Some(Meets::Follows),
        None if chains => Some(Meets::Keeps),
        _ => None,
    }
}

/// The copy of an authored write of `raw` to `target`, at the write's
/// `(source, priority, ttl)`, that applies `when` the edit it is kept over
/// lands.
pub(super) fn kept_copy(
    (target, raw): (ControlTarget, RtValue),
    (source, priority, ttl): (Source, i16, Option<u64>),
    when: When,
) -> Request {
    let mut copy = Request::new(target, RequestValue::Value(raw));
    copy.intent = Intent::Author;
    copy.source = source;
    copy.priority = priority;
    copy.ttl = ttl;
    copy.when = when;
    copy
}

/// What a waiting timed edit does to a control just authored that cancels
/// the edit: it `replaces` the control's module, or `chains` its own write
/// to it and the write was not `spared` (kept over the edit's, or never
/// applied).
pub(super) fn touches(replaces: Option<Touched>, chains: bool, spared: bool) -> Option<Touched> {
    replaces.or((chains && !spared).then_some(Touched::Written))
}

/// What a chained write of `value` records as it applies: the value as
/// the edit names it (a number, a switch or a choice), never an event.
fn recorded(value: &ControlValue, event: bool) -> Option<Authoring> {
    (!event).then(|| Authoring {
        value: value.clone(),
        origin: None,
        safe: None,
        then: Vec::new(),
        own: None,
        timed: true,
        chained: true,
    })
}
