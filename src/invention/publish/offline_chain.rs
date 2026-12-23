//! A timed edit's chained writes and the authored writes kept over them,
//! on an offline render: `timed_chain`'s rules, submitted to the render's
//! own queue under its graph's lock.
//!
//! One thing differs. An offline write applies as it is made, so its copy
//! waits on the landing alone ([`keep_offline_authored`]).

use crate::control_request::{
    Condition, ControlIndex, ControlTarget, Request, RequestId, RtValue, Source, When,
    CONDITION_CAPACITY,
};
use crate::invention::graph::{OfflineWrite, SignalGraph};
use crate::invention::publish::timed_chain::{
    check_chain_room, kept_copy, lands_with, lists, meets, resolve_chained, Meets,
};
use crate::invention::publish::timed_write::TIMED_WRITE_ROOM;
use crate::invention::runtime::GraphCommandError;
use crate::modules::control_scheduler::SurfaceDirectory;
use crate::ControlValue;

/// A write to a kept module, resolved and ready to chain to an edit.
pub(super) struct OfflineChained {
    request: Request,
    write: OfflineWrite,
}

/// Resolves `writes` (module, control, value) on an offline render's
/// `locked` graph, before the edit is queued. Refused with the live graph's
/// reasons (see `LiveGraph::resolve_chain`), so that nothing is queued, when
/// a module keeps its controls outside the request queue (an undeclared
/// control), a value does not fit its control, or fewer requests can wait
/// than there are writes. Each is recorded in the document as it applies
/// unless the edit adopts a document that holds it (`!recorded`), as a
/// reload's does.
pub(super) fn resolve_offline_chain(
    locked: &SignalGraph,
    surfaces: &SurfaceDirectory,
    (writes, recorded): (&[(String, String, ControlValue)], bool),
) -> Result<Vec<OfflineChained>, GraphCommandError> {
    if writes.is_empty() {
        return Ok(Vec::new());
    }
    let offline = locked.offline.as_ref();
    let offline = offline.ok_or(GraphCommandError::AudioThreadStopped)?;
    // No more than an offline render's timed writes may wait at once, too.
    let free = CONDITION_CAPACITY.saturating_sub(offline.sender.watch_slots().taken());
    let free = free.min(TIMED_WRITE_ROOM.saturating_sub(offline.waiting().1));
    check_chain_room(writes.len(), free)?;
    let generation = locked.request_generation();
    let surfaces = surfaces.lock().unwrap();
    let target = |module_id: &str, control| {
        let module_idx = locked.modules.get_index_of(module_id);
        Ok(ControlTarget {
            generation,
            module_idx: module_idx
                .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?,
            control,
        })
    };
    let resolve = |written: &(String, String, ControlValue)| {
        let (request, write) = resolve_chained(&surfaces, target, written)?;
        let (module_id, key, value) = written;
        let write = OfflineWrite {
            module_id: module_id.clone(),
            key: key.clone(),
            when: When::Now,
            beat: None,
            // As the edit names it, never an event.
            authored: (recorded && !write.event).then(|| value.clone()),
            generation,
            announced: false,
        };
        Ok(OfflineChained { request, write })
    };
    writes.iter().map(resolve).collect()
}

/// Submits `chain` on `locked`'s queue, each waiting on edit `edit`
/// applying, before the edit itself is queued, so the render has every
/// write waiting when it lands. Returns what each write is to. Never
/// fails, since the caller checked room for the chain and the edit under
/// the graph's lock; if it does (`QueueFull`), the edit is marked
/// cancelled, so the writes already queued are refused.
pub(super) fn submit_offline_chain(
    locked: &mut SignalGraph,
    edit: RequestId,
    chain: Vec<OfflineChained>,
) -> Result<Vec<(String, String)>, GraphCommandError> {
    let Some(offline) = locked.offline.as_mut() else {
        return Err(GraphCommandError::AudioThreadStopped);
    };
    let when = lands_with(edit);
    let mut chained = Vec::with_capacity(chain.len());
    for OfflineChained {
        mut request,
        mut write,
    } in chain
    {
        request.when = when;
        write.when = when;
        let Ok(id) = offline.sender.submit(request) else {
            offline.sender.cancelled(edit);
            return Err(GraphCommandError::QueueFull);
        };
        chained.push((write.module_id.clone(), write.key.clone()));
        offline.submitted(id, write);
    }
    Ok(chained)
}

/// Keeps an authored write of `raw` to control `index` (`key`) of
/// `module_id`, which just applied on an offline render's `locked` graph,
/// over the timed edit waiting there, as `Publisher::keep_authored` does on
/// a live one, by a copy at the write's `(source, priority, ttl)`. Returns
/// the edit it is kept over, or `None` with nothing queued. The copy of an
/// `authored` value is recorded in the document once it applies, after the
/// edit's change; one replaced, expired or refused is not. Each copy holds a
/// slot until the render takes it, so a host writing many times between
/// two renders can run out of room, and the write then cancels the edit,
/// as on a live graph whose queue fills.
pub(crate) fn keep_offline_authored(
    locked: &mut SignalGraph,
    (module_id, key): (&str, &str),
    (index, raw, authored): (ControlIndex, RtValue, Option<ControlValue>),
    (source, priority, ttl): (Source, i16, Option<u64>),
) -> Option<RequestId> {
    let target = ControlTarget {
        generation: locked.request_generation(),
        module_idx: locked.modules.get_index_of(module_id)?,
        control: index,
    };
    let offline = locked.offline.as_mut()?;
    offline.settle();
    let waiting = offline.edits.waiting()?;
    let chains = lists(&waiting.chained, (module_id, key));
    if meets(waiting.fate.settled(), chains) != Some(Meets::Keeps) {
        return None;
    }
    if offline.sender.watchers_full(false) || !offline.sender.has_room() {
        return None;
    }
    let edit = waiting.id;
    let when = When::Condition(Condition::kept_applied(edit));
    let copy = kept_copy((target, raw), (source, priority, ttl), when);
    let id = offline.sender.submit(copy).ok()?;
    let write = OfflineWrite {
        module_id: module_id.to_string(),
        key: key.to_string(),
        when,
        beat: None,
        authored,
        generation: target.generation,
        announced: false,
    };
    offline.submitted(id, write);
    offline
        .edits
        .ledger
        .kept(edit, format!("{module_id}.{key}"));
    Some(edit)
}
