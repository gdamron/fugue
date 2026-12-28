//! Authored control writes recorded in the retained document as the audio
//! thread applies them, not as they are made: a write refused, lost to a
//! higher rank or replaced at its sample never reaches the document, which
//! so always describes what plays.
//!
//! Outcomes arrive in the order the audio thread reported them, timed
//! edits' among them (see `PendingLog::take_steps`). The publisher takes
//! them in that order, adopting a timed edit that landed before recording
//! a write applied after it: so a write applied to a module an edit then
//! rebuilt is recorded, and then replaced by the edit's document, as it was
//! replaced in what plays.
//!
//! A commit recording a document of its own (an untimed change, a reload,
//! an edit batch, a timed edit adopted) forgets the writes not yet
//! recorded that it replaced, to a module it rebuilt or removed or to a
//! control it wrote (see [`Fence`]): recorded after it, they would say
//! what no longer plays. The writes recorded while its document was planned,
//! which that document lacks, are recorded again on top of it, but those it
//! replaced the same way (see [`Since`]).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use super::adopt::{adopt_into, sync_ledger};
use super::timed_chain::{lists, touches};
use super::timed_status::{CancelCause, Touched};
use super::{Authoring, DocumentStep, LiveGraph, Mirrors, PendingLog, PreparedChange, Publisher};
use crate::control_request::RequestId;
use crate::invention::authored_document;
use crate::invention::piece_controls::{own_control, OwnMove};
use crate::invention::reload::scalar_control_value;
use crate::invention::shown_controls::ShownControl;
use crate::invention::state::RuntimeState;
use crate::module_config::{names, replaced_by};
use crate::ControlValue;

/// The longest a caller waits for the audio thread to take what it was
/// handed: a device stream takes a write within a block or two, so a write
/// still waiting after this is held up by something other than the audio
/// thread's next callback (a stream stopped or stalled).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const APPLY_WAIT: Duration = Duration::from_millis(200);

impl LiveGraph {
    /// Waits, at most `bound`, until every authored write made so far has
    /// applied and been recorded, or been refused. Returns whether none is
    /// still waiting. A graph with no clock settles each write before the
    /// call making it returns, so it never waits.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn settle_authored(&self, bound: Duration) -> bool {
        let deadline = std::time::Instant::now() + bound;
        loop {
            self.adopt_landed();
            let pending = PendingLog::lock(&self.pending);
            if !pending.authoring() {
                return true;
            }
            drop(pending);
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Catches the retained document up with the audio thread, under the
    /// publisher (see the module docs).
    pub(super) fn catch_up(&self, publisher: &mut Publisher) {
        catch_up(publisher, &self.pending, self.mirrors());
    }

    /// Readies the timed edit waiting, if any, for an authored write to
    /// control `key` of `module_id` just made, `safe` from the edit it
    /// names (see `declared::Queued`), and records `now`, when the write
    /// applied as it was made rather than as a request (building, an undeclared
    /// control, a payload travelling in a publication).
    ///
    /// A timed edit waiting that would undo the write is cancelled (see
    /// [`touches`]), and reports why: the write may reach the audio thread
    /// before or after the edit lands, so only that makes the write what
    /// plays. One landed already is adopted: the write's outcome then says
    /// whether it plays (applied to the graph the edit built, or refused
    /// with the module it replaced).
    pub(crate) fn reconcile_authored(
        &self,
        (module_id, key): (&str, &str),
        safe: Option<RequestId>,
        now: Option<&Authoring>,
    ) {
        let mut publisher = self.lock();
        let touches = touches(
            publisher.timed_replaces(module_id, key),
            publisher.timed_chains(module_id, key),
            publisher.timed_id() == safe,
        );
        let mut cancelled = false;
        if let Some(touches) = touches {
            let cause = || CancelCause::authored_write((module_id, key), touches);
            cancelled = publisher.cancel_timed(cause);
            if !cancelled {
                self.catch_up(&mut publisher);
            }
        }
        if let Some(authoring) = now {
            record(&mut publisher, &self.state, (module_id, key), authoring);
        }
        if cancelled {
            // A graph with no clock renders only when asked: what waits on
            // the edit is refused now, not at the next write, so nothing is
            // left listed pending meanwhile.
            drop(publisher);
            self.settle();
        }
    }

    /// Cancels the timed edit waiting when it takes over module
    /// `module_id`'s instance and timed authored write to its payload
    /// control `key` was just queued: whenever it applies, the voices the
    /// edit adds keep the payload they were built with (see
    /// `Publisher::timed_payload_to_carried`).
    pub(crate) fn reconcile_timed_payload(&self, (module_id, key): (&str, &str)) {
        let mut publisher = self.lock();
        if !publisher.timed_payload_to_carried(module_id, key) {
            return;
        }
        let cause = || CancelCause::authored_write((module_id, key), Touched::Rebuilt);
        if publisher.cancel_timed(cause) {
            drop(publisher);
            self.settle();
        }
    }
}

/// Takes the timed edits' outcomes into the ledger, then every step the
/// pending log lists, in order, then adopts a timed edit that has landed
/// since (its outcome not yet received, so every write listed applied
/// before it).
pub(super) fn catch_up(
    publisher: &mut Publisher,
    pending: &Mutex<PendingLog>,
    mirrors: Mirrors<'_>,
) {
    let mut steps = {
        let mut pending = PendingLog::lock(pending);
        // The audio thread's outcomes for timed edits first, so an edit it
        // refused waits no longer, whenever its publication is freed.
        sync_ledger(publisher, &mut pending);
        pending.take_steps()
    };
    while let Some(step) = steps.pop_front() {
        match step {
            DocumentStep::Authored {
                module_id,
                key,
                authoring,
            } => record(publisher, mirrors.state, (&module_id, &key), &authoring),
            DocumentStep::Timed => adopt_into(publisher, (pending, mirrors), &mut steps),
        }
    }
    adopt_into(publisher, (pending, mirrors), &mut steps);
}

/// The authored writes a commit may replace, not yet recorded: each
/// control with what the retained document held for it before. A commit
/// records its own document (a reload's, an edit batch's, a timed edit's
/// as it is adopted), planned without them; one still to be recorded is
/// recorded on top of it, unless the commit rebuilt or removed its module
/// or wrote the control itself. Then what plays is the commit's: the write
/// applied, if at all, to the module replaced, or before the commit's own
/// write. So it is forgotten (see [`Fence::close`]).
pub(super) struct Fence<'a> {
    pending: &'a Mutex<PendingLog>,
    state: &'a Mutex<RuntimeState>,
    /// The timed edit being adopted, if the commit is one's. The writes
    /// safe from it follow its own, so they are not fenced.
    adopting: Option<RequestId>,
    held: Vec<((String, String), Option<serde_json::Value>)>,
    /// The piece's own controls before the commit, which the writes to them
    /// moved their settings by.
    own: Vec<ShownControl>,
}

impl<'a> Fence<'a> {
    /// Before the document changes: fences every authored write waiting in
    /// `pending`, and every one listed in `later`, yet to be recorded.
    pub(super) fn open(
        pending: &'a Mutex<PendingLog>,
        state: &'a Mutex<RuntimeState>,
        adopting: Option<RequestId>,
        later: &VecDeque<DocumentStep>,
    ) -> Self {
        let keys = fenced_keys(pending, adopting, later);
        let (held, own) = {
            let state = state.lock().unwrap();
            let with_held = |key| {
                let held = held(&state, &key);
                (key, held)
            };
            let document = state.document.as_ref();
            let own = document.map_or_else(Vec::new, |document| {
                let own = document
                    .shown_controls
                    .iter()
                    .filter(|shown| shown.is_own());
                own.cloned().collect()
            });
            (keys.into_iter().map(with_held).collect(), own)
        };
        Self {
            pending,
            state,
            adopting,
            held,
            own,
        }
    }

    /// Forgets, in the log and `later`, each write the commit replaced: to
    /// a module it `stopped` (rebuilt or removed), to a control it `writes`
    /// (to any value, the one the document holds included), or to a control
    /// whose document value it changed otherwise. Each kept one is followed
    /// by the commit's writes it would hide, made after it (see
    /// [`overtaken`]), as the document holds them now. One to a control of
    /// the piece's own is kept for each setting it moved that the commit
    /// left alone, whatever became of the control.
    pub(super) fn close(
        self,
        stopped: &[String],
        writes: &[(String, String)],
        later: &mut VecDeque<DocumentStep>,
    ) {
        if self.held.is_empty() && stopped.is_empty() {
            return;
        }
        let (pending, adopting, own) = (self.pending, self.adopting, self.own);
        let replaced: Vec<_> = {
            let state = self.state.lock().unwrap();
            (self.held.into_iter())
                .filter(|(key, was)| {
                    stopped.contains(&key.0) || writes.contains(key) || held(&state, key) != *was
                })
                .map(|(key, _)| key)
                .collect()
        };
        let mut moved: Vec<(String, String)> = Vec::new();
        let mut settle_own = |(module_id, key, authoring): (&str, &str, &mut Authoring)| {
            if !authoring.fenced(adopting) {
                return;
            }
            // Moved by the map before the first commit to fence it, whatever
            // has become of the control since.
            if authoring.own.is_none() {
                let entry = own_control(&own, module_id, key);
                authoring.own = entry.map(|entry| OwnMove::of(entry, &authoring.value));
            }
            if let Some(left) = &mut authoring.own {
                left.stands &= !lists(&replaced, (module_id, key));
                left.settings
                    .retain(|(m, k, _)| !stopped.contains(m) && !lists(writes, (m, k)));
                moved.extend(left.settings.iter().map(|(m, k, _)| (m.clone(), k.clone())));
            }
        };
        (later.iter_mut().filter_map(DocumentStep::authored_mut)).for_each(&mut settle_own);
        PendingLog::lock(pending)
            .authored_writes_mut()
            .for_each(&mut settle_own);
        let is_replaced = |module_id: &str, key: &str, authoring: &Authoring| {
            if authoring.safe_from(adopting) || authoring.own.is_some() {
                false
            } else if authoring.timed {
                // One to a control the commit writes is ordered by when
                // each applies (see `Committed::contested`).
                stopped.iter().any(|stopped| stopped == module_id)
            } else {
                lists(&replaced, (module_id, key))
            }
        };
        later.retain(|step| !(step.authored()).is_some_and(|(m, k, a)| is_replaced(m, k, a)));
        PendingLog::lock(pending).forget_authored(is_replaced);

        // Those kept, with the commit's writes each would hide, read with
        // the log unlocked (the state is locked first elsewhere).
        let kept = fenced_keys(pending, adopting, later);
        let (follows, hidden): (Vec<_>, _) = {
            let state = self.state.lock().unwrap();
            let moved: Vec<_> = moved.iter().map(|(m, k)| (&**m, &**k)).collect();
            let hidden = overtaken(&state, &moved, writes);
            let follows = (kept.into_iter())
                .map(|(module_id, key)| {
                    let then: Vec<_> = overtaken(&state, &[(&module_id, &key)], writes)
                        .into_iter()
                        .map(|(_, key, value)| (key, value))
                        .collect();
                    (module_id, key, then)
                })
                .filter(|(_, _, then)| !then.is_empty())
                .collect();
            (follows, hidden)
        };
        if follows.is_empty() && hidden.is_empty() {
            return;
        }
        let follow = |(module_id, key, authoring): (&str, &str, &mut Authoring)| {
            let follows = (follows.iter()).find(|(m, k, _)| m == module_id && k == key);
            if !authoring.fenced(adopting) {
                return;
            }
            if let Some((_, _, then)) = follows {
                authoring.then.extend_from_slice(then);
            }
            if let Some(own) = &mut authoring.own {
                own.settings.extend_from_slice(&hidden);
            }
        };
        (later.iter_mut().filter_map(DocumentStep::authored_mut)).for_each(follow);
        PendingLog::lock(pending)
            .authored_writes_mut()
            .for_each(follow);
    }
}

/// The control of each write a commit fences, in `pending` and `later`
/// (see [`Authoring::fenced`]).
fn fenced_keys(
    pending: &Mutex<PendingLog>,
    adopting: Option<RequestId>,
    later: &VecDeque<DocumentStep>,
) -> Vec<(String, String)> {
    let key = |(module_id, key, authoring): (&str, &str, &Authoring)| {
        let fenced = authoring.fenced(adopting);
        fenced.then(|| (module_id.to_string(), key.to_string()))
    };
    let mut keys: Vec<_> = PendingLog::lock(pending)
        .authored_writes()
        .filter_map(key)
        .collect();
    keys.extend((later.iter().filter_map(DocumentStep::authored)).filter_map(key));
    keys
}

/// The authored writes the retained document recorded after a change was
/// planned from it, which the document it records lacks, oldest first.
pub(super) struct Since {
    writes: Vec<(String, String, ControlValue)>,
    /// The invention's path as they were recorded, which a relative asset
    /// path they name is relative to.
    origin: Option<PathBuf>,
}

impl Since {
    /// What `state` recorded since `prepared` was planned; `None` when it
    /// no longer keeps them all (see `RuntimeState::authored_log`).
    pub(super) fn of(prepared: &PreparedChange, state: &Mutex<RuntimeState>) -> Option<Self> {
        let state = state.lock().unwrap();
        let writes = match prepared.authored_at {
            Some(at) => state
                .authored_log
                .last(state.authored_epoch.checked_sub(at)?)?,
            None => Vec::new(),
        };
        let origin = state.source_path().map(Path::to_path_buf);
        Some(Self { writes, origin })
    }

    /// Records them again on top of the document the commit just retained,
    /// all but those it replaced: to a module it `stopped` (the module
    /// playing was built from its document) or a control it `writes` (its
    /// write follows). Before the commit's fence closes, so a write still
    /// to be recorded that follows one of them is kept.
    pub(super) fn rebase(
        self,
        state: &Mutex<RuntimeState>,
        stopped: &[String],
        writes: &[(String, String)],
    ) {
        if self.writes.is_empty() {
            return;
        }
        let mut state = state.lock().unwrap();
        let replaced = |module_id: &str, key: &str| {
            stopped.iter().any(|m| m == module_id) || lists(writes, (module_id, key))
        };
        let mut earlier = self.writes;
        earlier.retain(|(module_id, key, _)| !replaced(module_id, key));
        let made: Vec<_> = (earlier.iter())
            .map(|(module_id, key, _)| (module_id.as_str(), key.as_str()))
            .collect();
        let overtaken = overtaken(&state, &made, writes);
        for (module_id, key, value) in earlier {
            state.record_rebased(self.origin.as_deref(), (&module_id, &key), &value);
        }
        // Then those of the commit's own they would hide, made after.
        for (module_id, key, value) in &overtaken {
            state.record_authored_control(module_id, key, value);
        }
    }

    /// Folds them into the document of the timed edit just queued, as a
    /// write recorded while it waits is (see `record`): all but those to a
    /// module it rebuilds or a control it writes as it lands.
    pub(super) fn fold_into(self, publisher: &mut Publisher) {
        for (module_id, key, value) in self.writes {
            let kept = publisher.timed_keeps(&module_id, &key);
            if kept && !publisher.timed_chains(&module_id, &key) {
                publisher.fold_timed(&module_id, &key, &value);
            }
        }
    }
}

/// The controls a change writes (`writes`) that applied after authored
/// writes to the controls `earlier` of their module, where one of the two
/// replaces the other (see
/// [`ConfigKey::replacing`](crate::module_config::ConfigKey::replacing)),
/// with the values `state`'s document holds for them: recorded again after
/// `earlier` is, so the document records them in the order they applied.
/// One no control takes is left as the document holds it.
pub(super) fn overtaken(
    state: &RuntimeState,
    earlier: &[(&str, &str)],
    writes: &[(String, String)],
) -> Vec<(String, String, ControlValue)> {
    let Some(document) = state.document.as_ref() else {
        return Vec::new();
    };
    let replaces = |module_id: &str, whole: &str, key: &str| {
        let Some(info) = state.modules.get(module_id) else {
            return false;
        };
        let keys = state.replacing.config_keys(&info.module_type);
        replaced_by(keys, whole)
            .iter()
            .any(|replaced| names(replaced, key))
    };
    let hidden = |module_id: &str, key: &str| {
        (earlier.iter())
            .any(|(m, k)| *m == module_id && (replaces(m, k, key) || replaces(m, key, k)))
    };
    (writes.iter())
        .filter(|(module_id, key)| hidden(module_id, key))
        .filter_map(|(module_id, key)| {
            let held = authored_document::held_control(document, module_id, key)?;
            let value = scalar_control_value(&held)?;
            Some((module_id.clone(), key.clone(), value))
        })
        .collect()
}

/// What the retained document holds for control `key` of `module_id`.
fn held(state: &RuntimeState, (module_id, key): &(String, String)) -> Option<serde_json::Value> {
    authored_document::held_control(state.document.as_ref()?, module_id, key)
}

/// Records an authored write that applied, under the publisher, in the
/// retained document and the module's stored config. A relative asset path
/// is recorded relative to the retained document's directory (see
/// `RuntimeState::rebased`).
///
/// It is recorded in the document of a timed edit waiting too, which would
/// otherwise lose it as it is adopted, unless what plays loses it then:
///
/// - The edit rebuilds or removes the module, or replaces the control.
/// - The edit writes the control as it lands. A write kept over the edit's
///   is recorded again as its copy applies (see `Publisher::keep_authored`).
///   A timed one is recorded all the same: the edit's write, recorded as it
///   applies, replaces it then, and leaves it should it never apply.
///
/// One to a control of the piece's own is recorded as a write to it and one
/// to each setting it moved (see `piece_controls::record`), each under the
/// same rule.
fn record(
    publisher: &mut Publisher,
    state: &Mutex<RuntimeState>,
    (module_id, key): (&str, &str),
    authoring: &Authoring,
) {
    let mut state = state.lock().unwrap();
    // A timed edit's own write, applied after the edit, changes nothing
    // unless a write recorded since has.
    if authoring.chained && state.holds(module_id, key, &authoring.value) {
        return;
    }
    let origin = authoring.origin.as_deref();
    let value = state.rebased(origin, (module_id, key), &authoring.value);
    let entry = (state.document.as_ref()).and_then(|document| document.own_control(module_id, key));
    let own = (authoring.own.clone()).or_else(|| Some(OwnMove::of(entry?, &value)));
    let mut record = |module_id: &str, key: &str, value: &ControlValue| {
        let chained = !authoring.timed && publisher.timed_chains(module_id, key);
        if publisher.timed_keeps(module_id, key) && !chained {
            publisher.fold_timed(module_id, key, value);
        }
        state.record_authored_control(module_id, key, value);
    };
    if let Some(own) = own {
        if own.stands {
            record(module_id, key, &value);
        }
        for (module_id, key, value) in &own.settings {
            record(module_id, key, value);
        }
        return;
    }
    record(module_id, key, &value);
    // The commit's writes that applied after it, in the same order, the
    // timed edit's document included.
    for (key, value) in &authoring.then {
        record(module_id, key, value);
    }
}
