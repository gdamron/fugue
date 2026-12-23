//! Delivering a write to a running graph: submitted to the audio thread's
//! request queue, or handed over with a topology recompiled for it.

use std::sync::MutexGuard;

use super::deliver::{Target, QUEUE_FULL, SCHEDULE_UNTIMED};
use super::options::{Checked, Queued, Write, WriteOptions, STALE};
use super::{DeclaredSurface, RequestPort, Route};
use crate::control_request::{ControlTarget, Request, RequestId, RequestValue, RtValue, When};
use crate::invention::publish::timed_write::{self, WriteTime};
use crate::invention::publish::{
    kept_until, Authoring, CancelCause, PendingLog, PendingWrite, PreparedChange, Publisher,
};
use crate::payload::Payload;
use crate::{ControlValue, LoggedBeat};

const CHAINS_FULL: &str = "Too many requests wait on another; try again once some apply";

impl DeclaredSurface {
    /// Delivers a write to the running module `port` leads to.
    pub(super) fn deliver_live(
        &self,
        port: &RequestPort,
        target: Target,
        write: Write,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        // Off the publisher's lock, since what it frees must not drop under
        // it.
        port.reclaimer.reclaim_unthreaded();
        let publisher = (port.publisher.upgrade()).ok_or("The audio thread has stopped")?;
        let mut publisher = publisher.lock().unwrap();
        self.check_still(|route| matches!(route, Route::Live(_)))?;
        // A kept controller can outlive the audio graph: never queue a
        // request nothing will drain.
        if !publisher.audio_alive() {
            return Err("The audio thread has stopped".into());
        }
        let place = publisher
            .control_target(&port.module_id, target.index)
            .map_err(|error| error.to_string())?;
        let (value, shown, record) = match write {
            Write::Value(value) => (RequestValue::Value(value), None, None),
            Write::Payload(payload, shown, None) => {
                (RequestValue::Payload(payload), Some(shown), None)
            }
            Write::Payload(payload, shown, Some(mut checked)) => {
                admit(port, &mut publisher, &checked, place, options)?;
                // A write retargeting its module travels in the topology
                // recompiled for it (see `publish::retarget`).
                let written = (std::mem::take(&mut checked.targets), checked.ramps);
                let recompile = (port.retarget).prepare(&publisher, &port.module_id, written);
                if let Some(recompile) = recompile {
                    let write = (payload, shown, checked);
                    return self.publish_live(port, publisher, recompile, target, write);
                }
                (
                    RequestValue::Payload(payload),
                    Some(shown),
                    Some(checked.record),
                )
            }
        };
        let request = options.request(place, value, target);
        let queued = self.submit_live(port, &mut publisher, target, request, shown, options)?;
        if let Some(record) = record {
            record();
        }
        // Settled with no lock held: other writers carry on, and a request
        // one of them queues meanwhile applies in the same block or theirs.
        drop(publisher);
        if let Some(settler) = &port.settler {
            settler.settle();
        }
        Ok(queued)
    }

    /// Publishes a schedule that changes its targets with the topology
    /// recompiled for it, not as a request: it lands whatever its rank or
    /// ttl, as the last write made, and reads back as what plays.
    fn publish_live(
        &self,
        port: &RequestPort,
        mut publisher: MutexGuard<Publisher>,
        recompile: PreparedChange,
        target: Target,
        (payload, shown, checked): (Payload, ControlValue, Checked),
    ) -> Result<Queued, String> {
        let change = (recompile, port.module_id.as_str());
        let handed = (target.index, payload);
        let published = (port.retarget).publish(&mut publisher, &port.pending, change, handed);
        let replaced = match published {
            Ok(replaced) => replaced,
            Err((error, refused)) => {
                drop(publisher);
                drop(refused);
                return Err(error);
            }
        };
        self.show(target.index, shown, None);
        (checked.record)();
        let generation = publisher.generation();
        // What the recompile replaced is freed off the lock.
        drop(publisher);
        drop(replaced);
        if let Some(settler) = &port.settler {
            settler.settle();
        }
        // No timed edit waits (`Retarget::prepare` publishes none while one
        // does), so none can overtake it, and a payload is never kept.
        Ok(Queued {
            published: Some(generation),
            ..Queued::default()
        })
    }

    /// Submits `request` under the publisher's lock, and records it pending
    /// and as `shown`.
    fn submit_live(
        &self,
        port: &RequestPort,
        publisher: &mut Publisher,
        target: Target,
        mut request: Request,
        shown: Option<ControlValue>,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        // A payload is listed pending by its read-back, which the session log
        // records once it applies (see `PendingWrite::raw`).
        let (read, raw) = match &request.value {
            RequestValue::Value(value) => (self.table.value(target.index, *value), Some(*value)),
            _ => (shown.clone(), None),
        };
        // The log is locked before anything is submitted, the copy included,
        // so neither's outcome can be received before the write is recorded.
        let mut pending = PendingLog::lock(&port.pending);
        pending.settle();
        let beat = match options.time {
            Some(time) => place_in_time(port, (publisher, &mut pending), &mut request, time)?,
            None => None,
        };
        let (source, when, ttl) = (request.source, request.when, request.ttl);

        let (safe, kept) = keep(port, publisher, target, (request.target, raw), options);
        let submitted = match &kept {
            Some((_, id)) => port.requests.submit_as(*id, request),
            None => port.requests.submit(request),
        };
        let Ok(id) = submitted else {
            // Never with a copy, as `keep_authored` kept it only with room
            // for this write too. A write not made is not to play: its copy,
            // waiting on it, is refused at the drain's next segment start,
            // and the edit is left alone.
            if let Some((_, id)) = kept {
                port.requests.cancelled(id);
            }
            return Err(QUEUE_FULL.into());
        };

        // Under the publisher's lock, so reads report the last write
        // submitted.
        if let Some(shown) = shown {
            self.show(target.index, shown, None);
        }
        if let (Some(key), Some(value)) = (self.table.key(target.index), read) {
            let write = PendingWrite {
                module_id: port.module_id.clone(),
                key,
                value,
                raw,
                beat,
                source,
                when,
                expires: port.requests.expires_by(ttl),
                announced: options.announced,
                awaited: options.awaited,
                // Safe from the timed edit it was kept over, or that landed
                // before it: its record follows that edit's.
                authored: options.authored.map(|authoring| Authoring {
                    safe,
                    ..authoring.clone()
                }),
            };
            let copy = safe.zip(kept);
            let copy = copy.map(|(edit, (copy, _))| (copy, kept_until(edit, id)));
            record_pending(&mut pending, id, write, copy);
        }
        Ok(Queued {
            safe,
            id: Some(id),
            ..Queued::default()
        })
    }
}

/// Keeps a copy of the write of `raw` to `place` over a waiting timed edit
/// that writes its control too. Returns the edit the write is safe from, if
/// any (one it was kept over, or one that landed before it), and the id its
/// copy was submitted as with the one it must be.
fn keep(
    port: &RequestPort,
    publisher: &mut Publisher,
    target: Target,
    (place, raw): (ControlTarget, Option<RtValue>),
    options: &WriteOptions,
) -> (Option<RequestId>, Option<(RequestId, RequestId)>) {
    // Never kept on a graph with no clock: there the copy's hold, at a
    // sample that never passes, would refuse every later write to the
    // control. The edit is cancelled instead.
    let clocked = port.settler.is_none();
    let kept = match (raw, target.authored) {
        // A timed write is never kept: the later of it and the edit plays
        // (see `publish::timed_write`).
        _ if options.time.is_some() => None,
        (Some(raw), Some(key)) if clocked => {
            let control = (port.module_id.as_str(), key);
            let write = (raw, target.event, options);
            publisher.keep_authored(control, place, write, &port.requests)
        }
        // Any other authored write (a payload, one on a graph with no
        // clock) queued after an edit landed follows its writes too, as
        // one kept would.
        _ if options.authored.is_some() => publisher.timed_landed().map(|id| (id, None)),
        _ => None,
    };
    kept.map_or((None, None), |(safe, kept)| {
        (Some(safe), kept.map(|kept| (kept.copy, kept.write)))
    })
}

/// Records `write`, submitted as `id`, pending with its copy, given as its
/// id and when it applies. The copy applying, too, is this write's, though
/// only the write is announced: the copy is the edit's.
fn record_pending(
    pending: &mut PendingLog,
    id: RequestId,
    write: PendingWrite,
    copy: Option<(RequestId, When)>,
) {
    if let Some((copy, when)) = copy {
        let copied = PendingWrite {
            when,
            announced: false,
            awaited: false,
            ..write.clone()
        };
        pending.submitted(copy, copied);
    }
    pending.submitted(id, write);
}

/// Refuses a schedule write built against a graph that has changed since, or
/// one that is timed, and cancels the timed edit it races.
fn admit(
    port: &RequestPort,
    publisher: &mut Publisher,
    checked: &Checked,
    place: ControlTarget,
    options: &WriteOptions,
) -> Result<(), String> {
    if checked.generation != Some(place.generation) {
        return Err(STALE.into());
    }
    if options.time.is_some() {
        return Err(SCHEDULE_UNTIMED.into());
    }
    if publisher.timed_races(&port.module_id, &checked.targets) {
        // Sure of its room first, so a full queue never cancels the edit, as
        // a change publishing is.
        if !port.requests.has_room() {
            return Err(QUEUE_FULL.into());
        }
        let cause = || CancelCause::ScheduleWrite {
            module_id: port.module_id.clone(),
        };
        if !publisher.cancel_timed(cause) {
            return Err(STALE.into());
        }
    }
    Ok(())
}

/// Sets when `request` applies to `time`, and returns the beat it is due on.
fn place_in_time(
    port: &RequestPort,
    locked: (&mut Publisher, &mut PendingLog),
    request: &mut Request,
    time: WriteTime,
) -> Result<Option<LoggedBeat>, String> {
    let reserved = request.reserved;
    let conditions = match &request.value {
        RequestValue::Payload(_) => Err(timed_write::PAYLOAD_UNCHAINED),
        _ if port.requests.watchers_full(reserved) => Err(CHAINS_FULL),
        _ => Ok(()),
    };
    let timed = timed_write::resolve(time, &port.module_id, locked, (conditions, reserved))?;
    // Counted from now as the sender would count it, so the log knows the
    // sample it is due on.
    request.when = match timed.when {
        When::AfterSamples(samples) => {
            When::AtSample(port.requests.rendered().saturating_add(samples))
        }
        when => when,
    };
    Ok(timed.beat)
}
