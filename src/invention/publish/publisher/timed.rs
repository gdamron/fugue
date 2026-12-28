//! The publisher's side of a timed structural edit (see
//! `graph::publication::landing`): queued as a request with a `when`, it
//! leaves the publisher at the generation it was prepared against until
//! the audio thread lands it, and is adopted then.
//!
//! One timed edit waits at a time. Any other change publishing while it
//! waits cancels it: that change was prepared against the graph that is
//! playing, so it stands, and the timed edit is refused. One that finds
//! the edit landed and not yet adopted is refused instead (`TopologyMoved`,
//! nothing changed), as any change prepared against a generation that has
//! moved is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::{Published, Publisher, Refused};
use crate::control_request::{
    Condition, ControlTarget, QueueFull, Request, RequestId, RequestSender, RequestValue, RtValue,
    When,
};
use crate::invention::declared::{RequestPort, WriteOptions};
use crate::invention::graph::{Fate, TIMED_EDIT_MODULE};
use crate::invention::piece_controls::PieceChange;
use crate::invention::publish::change::{
    own_touched, payload_to_carried, BuiltModule, PreparedChange, TopologyMirror,
};
use crate::invention::publish::rebind::Packed;
use crate::invention::publish::timed::refuse_untimable;
use crate::invention::publish::timed_chain::{kept_copy, lists, meets, Meets};
use crate::invention::publish::timed_status::{CancelCause, Ledger, Touched};
use crate::invention::runtime::GraphCommandError;
use crate::invention::state::RuntimeState;
use crate::payload::Payload;
use crate::ControlValue;
use indexmap::IndexMap;

/// Runs on the runtime state as a timed edit is adopted: records what it
/// changed in the document, as it applies.
pub(crate) type Retain = Box<dyn FnOnce(&mut RuntimeState) + Send>;

/// A timed edit queued and not yet adopted.
pub(crate) struct Waiting {
    id: RequestId,
    fate: Fate,
    /// The topology once it lands.
    mirror: TopologyMirror,
    built: IndexMap<String, BuiltModule>,
    /// What it makes of the piece's own controls, when it declares them.
    piece: Option<PieceChange>,
    retain: Retain,
    /// Where its built modules' surfaces submit once adopted.
    port: RequestPort,
    /// The schedules it hands surviving schedulers as it lands, recorded
    /// once it is adopted; a refused one records nothing.
    packed: Packed,
    /// Authored control writes made while it waits to modules it keeps,
    /// recorded again once `retain` has run (see [`Publisher::fold_timed`]).
    folded: Vec<(String, String, ControlValue)>,
    /// The controls of modules it keeps that it writes as it lands (see
    /// [`Publisher::chain_timed`]).
    chained: Vec<(String, String)>,
}

/// A timed edit the audio thread landed, adopted by the publisher: what it
/// replaced and built, for the runtime's other mirrors.
pub(crate) struct Adopted {
    pub(crate) id: RequestId,
    pub(crate) published: Published,
    pub(crate) retain: Retain,
    pub(crate) port: RequestPort,
    /// Authored writes folded into it, to record after `retain`.
    pub(crate) folded: Vec<(String, String, ControlValue)>,
    /// The controls of modules it kept that it wrote as it landed.
    pub(crate) chained: Vec<(String, String)>,
}

impl Publisher {
    /// Queues `prepared` to land on the audio thread `when` (any `when`
    /// but `Now`), refused after `ttl` samples, and returns the request's
    /// id. `retain` runs, and its built modules' surfaces submit to `port`,
    /// once it is adopted. Refused with nothing queued as [`Self::publish`]
    /// refuses a change, when the change edits nothing, or while another
    /// timed edit waits (`ControlError`).
    ///
    /// `before` runs once every check has passed, with the id the edit is
    /// about to be queued with: requests submitted there that wait on it
    /// applying are queued ahead of it, so none can miss it. Refused, with
    /// the edit not queued, when `before` refuses (having queued nothing),
    /// or leaves no room for the edit: what it queued is refused then.
    #[allow(clippy::result_large_err)]
    pub(crate) fn publish_timed(
        &mut self,
        mut prepared: PreparedChange,
        when: When,
        ttl: Option<u64>,
        retain: Retain,
        port: RequestPort,
        before: impl FnOnce(RequestId) -> Result<(), GraphCommandError>,
    ) -> Result<RequestId, Refused> {
        let refuse = |error, change| Err(Refused { error, change });
        if prepared.base_generation != self.generation {
            return refuse(GraphCommandError::TopologyMoved, prepared);
        }
        if !self.audio_alive() {
            return refuse(GraphCommandError::AudioThreadStopped, prepared);
        }
        if let Err(error) = refuse_untimable(self.timed.is_some(), prepared.publication.is_some()) {
            return refuse(error, prepared);
        }
        if !self.requests.has_room() {
            return refuse(GraphCommandError::QueueFull, prepared);
        }
        let id = self.requests.take_id();
        if let Err(error) = before(id) {
            return refuse(error, prepared);
        }
        let mut publication = prepared.publication.take().expect("checked above");
        self.stamp(&mut publication, &prepared.mirror);
        let fate = Fate::default();
        publication.fate = Some(fate.guard());
        let mut edit = Request::edit(self.generation, Payload::owned(publication));
        edit.target.module_idx = TIMED_EDIT_MODULE;
        edit.when = when;
        edit.ttl = ttl;
        // `before` left room for it while submissions are serialized, as
        // they are under the publisher.
        let id = match self.requests.submit_as(id, edit) {
            Ok(id) => id,
            Err(QueueFull(edit)) => {
                // What `before` queued waits on an edit that never comes.
                self.requests.cancelled(id);
                let RequestValue::Edit(payload) = edit.value else {
                    unreachable!("the queue hands back the request it was given");
                };
                prepared.publication = payload.take_owned().ok();
                return refuse(GraphCommandError::QueueFull, prepared);
            }
        };
        self.set_timed(Some(Waiting {
            id,
            fate,
            mirror: prepared.mirror,
            built: prepared.built,
            piece: prepared.piece,
            retain,
            port,
            packed: prepared.packed,
            folded: Vec::new(),
            chained: Vec::new(),
        }));
        Ok(id)
    }

    /// Sets or clears the timed edit waiting, and the flag mirroring it.
    fn set_timed(&mut self, waiting: Option<Waiting>) {
        // A hint for the reclaimer only: whatever acts on a timed edit
        // takes the publisher lock, so `Relaxed` is enough. A stale `false`
        // delays adoption to the next tick or the next lock.
        self.timed_flag.store(waiting.is_some(), Ordering::Relaxed);
        self.timed = waiting;
    }

    /// Whether a timed edit waits, readable without the publisher lock:
    /// a hint, as [`Self::set_timed`] says.
    pub(crate) fn timed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.timed_flag)
    }

    /// Whether a timed edit waits: queued, and neither adopted nor known
    /// to be refused.
    pub(crate) fn timed_waiting(&self) -> bool {
        self.timed.is_some()
    }

    /// Adopts the timed edit the audio thread has landed, as
    /// [`Self::publish`] adopts a change: the next generation, with its
    /// mirror. Forgets one that was refused or expired. Call it before
    /// anything is resolved against the mirror.
    pub(crate) fn adopt(&mut self) -> Option<Adopted> {
        // One read: a second could see it land after the first missed it.
        match self.timed.as_ref()?.fate.settled() {
            None => return None,
            Some(false) => {
                self.set_timed(None);
                return None;
            }
            Some(true) => {}
        }
        let waiting = self.timed.take()?;
        self.set_timed(None); // for the flag: `take` cleared `timed`
        self.generation += 1;
        // Releases every request and write queued before it to the audio
        // thread, which then knows nothing is tagged older (see `landing`).
        self.published.store(self.generation, Ordering::Release);
        let previous = std::mem::replace(&mut self.mirror, waiting.mirror);
        self.taps.close_gone(&self.mirror);
        Some(Adopted {
            id: waiting.id,
            published: Published {
                previous: previous.modules.into_keys().collect(),
                built: waiting.built,
                written: waiting.packed.written,
            },
            retain: waiting.retain,
            port: waiting.port,
            folded: waiting.folded,
            chained: waiting.chained,
        })
    }

    /// Forgets timed edit `id` if it is the one waiting: the audio thread
    /// refused it (expired, say), so it never lands. Its fate settles only
    /// once its publication is freed, which the audio side may hold back
    /// after sending the refusal, and the next timed edit is not refused
    /// for one already known gone. Nothing when another waits, or it landed.
    pub(crate) fn timed_refused(&mut self, id: RequestId) {
        let gone = self.timed.as_ref().is_some_and(|waiting| {
            // The audio thread refuses only what it did not land, but a
            // render that panicked settles every edit stopped, one that
            // landed included: that one is still to adopt.
            waiting.id == id && waiting.fate.settled() != Some(true)
        });
        if gone {
            self.set_timed(None);
        }
    }

    /// Whether the timed edit waiting, if any, races a payload write to
    /// `module_id` resolved against the graph that is playing to write
    /// `targets` (a schedule): it re-resolved the schedule the write
    /// replaces, or it rebuilds or removes a module the write would go on
    /// writing. Such a write publishes as a change does: it cancels the
    /// edit ([`Self::cancel_timed`]), or is stale once the edit has landed.
    pub(crate) fn timed_races(&self, module_id: &str, targets: &[String]) -> bool {
        self.timed
            .as_ref()
            .is_some_and(|waiting| waiting.packed.races(module_id, targets))
    }

    /// Clears the way for a change publishing now: cancels a timed edit
    /// still waiting, recording `cause` (see [`Self::ledger`]). False when
    /// it has landed and is not yet adopted: the change was prepared
    /// against a generation that has moved.
    pub(crate) fn cancel_timed(&mut self, cause: impl FnOnce() -> CancelCause) -> bool {
        let Some(waiting) = &self.timed else {
            return true;
        };
        if waiting.fate.cancel() {
            let id = waiting.id;
            self.requests.cancelled(id);
            self.ledger.cancelled(id, cause());
        } else if waiting.fate.landed() {
            return false;
        }
        self.set_timed(None);
        true
    }

    /// The id of the timed edit waiting, if any.
    pub(crate) fn timed_id(&self) -> Option<RequestId> {
        self.timed.as_ref().map(|waiting| waiting.id)
    }

    /// The timed edit waiting, when it has landed and is not yet adopted:
    /// a write queued now applies after its writes.
    pub(crate) fn timed_landed(&self) -> Option<RequestId> {
        let waiting = self.timed.as_ref()?;
        (waiting.fate.settled() == Some(true)).then_some(waiting.id)
    }

    /// What the timed edit waiting, if any, does to module `id` as a write
    /// to its control `key` meets it (see [`TopologyMirror::touched`]).
    pub(crate) fn timed_replaces(&self, id: &str, key: &str) -> Option<Touched> {
        let waiting = self.timed.as_ref()?;
        if !self.mirror.modules.contains_key(id) {
            return None;
        }
        if let Some(own) = self.mirror.own_controls(id) {
            let edit = (&waiting.mirror, &waiting.built, waiting.piece.as_ref());
            return own_touched((own, key), edit, &waiting.chained);
        }
        waiting.mirror.touched(&waiting.built, (id, key))
    }

    /// Whether the timed edit waiting, if any, leaves alone what a write to
    /// control `key` of module `id` recorded: a control of the piece's own
    /// stands where it was put though the edit undoes a setting it moved.
    pub(crate) fn timed_keeps(&self, id: &str, key: &str) -> bool {
        if self.mirror.own_controls(id).is_none() {
            return self.timed_replaces(id, key).is_none();
        }
        let declares = self.timed.as_ref().and_then(|edit| edit.piece.as_ref());
        !declares.is_some_and(|declares| declares.unsets(key))
    }

    /// Whether control `key` of module `id` is a payload to an instance the
    /// timed edit waiting takes over (see [`payload_to_carried`]).
    pub(crate) fn timed_payload_to_carried(&self, id: &str, key: &str) -> bool {
        let waiting = self.timed.as_ref();
        waiting.is_some_and(|waiting| payload_to_carried(&waiting.built, (id, key)))
    }

    /// Folds an authored write to a module the timed edit waiting keeps
    /// into it, so its retained document records the write again as it is
    /// adopted rather than lose it. The last write to each control stands.
    /// Nothing when none waits.
    pub(crate) fn fold_timed(&mut self, module_id: &str, key: &str, value: &ControlValue) {
        let Some(waiting) = self.timed.as_mut() else {
            return;
        };
        let folded = &mut waiting.folded;
        folded.retain(|(module, control, _)| module != module_id || control != key);
        folded.push((module_id.to_string(), key.to_string(), value.clone()));
    }

    /// Whether the timed edit waiting writes control `key` of `module_id`
    /// as it lands (see [`Self::chain_timed`]).
    pub(crate) fn timed_chains(&self, module_id: &str, key: &str) -> bool {
        let waiting = self.timed.as_ref();
        waiting.is_some_and(|waiting| lists(&waiting.chained, (module_id, key)))
    }

    /// Notes the controls of modules it keeps that the timed edit waiting
    /// writes as it lands, so an authored write to one is kept over it
    /// (see [`Self::keep_authored`]).
    pub(crate) fn chain_timed(&mut self, chained: Vec<(String, String)>) {
        if let Some(waiting) = self.timed.as_mut() {
            waiting.chained = chained;
        }
    }

    /// Readies an authored write of `raw` to control `key` of `module_id`
    /// (at `target`, in the graph that is playing), about to be queued,
    /// against the timed edit waiting, and returns the edit it is safe from
    /// (one whose write to the control does not replace it, see
    /// `LiveGraph::reconcile_authored`) with the copy it queued, if any.
    /// The write must then be queued with the copy's [`Kept::write`] id,
    /// straight after it (see `timed_chain` for when one is kept).
    ///
    /// `None`, with nothing queued, when it follows no edit and none keeps
    /// it: an event is not kept, nor a write when no more requests can wait
    /// or `requests`, the sender it goes through, has no room for both.
    pub(crate) fn keep_authored(
        &mut self,
        (module_id, key): (&str, &str),
        target: ControlTarget,
        (raw, event, options): (RtValue, bool, &WriteOptions),
        requests: &RequestSender,
    ) -> Option<(RequestId, Option<Kept>)> {
        let waiting = self.timed.as_ref()?;
        let chains = !event && lists(&waiting.chained, (module_id, key));
        if meets(waiting.fate.settled(), chains)? == Meets::Follows {
            return Some((waiting.id, None));
        }
        // Room for the write itself after it, through the same sender (and
        // its reserve), so a kept write is always made.
        if requests.watchers_full(false) || !requests.has_room_for(2) {
            return None;
        }
        let id = waiting.id;
        let write = requests.take_id();
        let standing = (options.source, options.priority, options.ttl);
        let copy = kept_copy((target, raw), standing, kept_until(id, write));
        let copy = requests.submit(copy).ok()?;
        self.ledger.kept(id, format!("{module_id}.{key}"));
        Some((id, Some(Kept { copy, write })))
    }

    /// Every recent timed edit's status (see `timed_status`).
    pub(crate) fn ledger(&mut self) -> &mut Ledger {
        &mut self.ledger
    }
}

/// A write kept over a timed edit (see [`Publisher::keep_authored`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kept {
    /// The copy, applying as the edit lands.
    pub(crate) copy: RequestId,
    /// The id the write must be queued with, which the copy waits on.
    pub(crate) write: RequestId,
}

/// When `write`, kept over timed edit `edit`, is copied to apply: as the
/// edit lands, if `write` applied.
pub(crate) fn kept_until(edit: RequestId, write: RequestId) -> When {
    When::Condition(Condition::kept(edit, write))
}
