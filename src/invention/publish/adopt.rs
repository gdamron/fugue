//! Adopting a timed edit the audio thread has landed, and taking what
//! became of the others into the ledger: under the publisher, whenever it
//! is taken, and on the reclaimer thread's cadence.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use indexmap::IndexMap;

use super::publisher::Adopted;
use super::{authored, DocumentStep, LiveGraph, Mirrors, PendingLog, Publisher};
use crate::control_request::{Outcome, Refusal};
use crate::invention::audio_assets;
use crate::invention::orchestration::ModulePorts;
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::state::RuntimeState;

/// Adopts the timed edit the audio thread landed, if any, under
/// `publisher`: the publisher's side, then the runtime's mirrors and
/// document, as `LiveGraph::commit_with` commits a change. `later` lists
/// the steps still to be recorded after it.
pub(super) fn adopt_into(
    publisher: &mut Publisher,
    (pending, mirrors): (&Mutex<PendingLog>, Mirrors<'_>),
    later: &mut VecDeque<DocumentStep>,
) {
    let Some(Adopted {
        id,
        mut published,
        retain,
        port,
        folded,
        chained,
    }) = publisher.adopt()
    else {
        return;
    };
    // Under the publisher, as a commit records them.
    for schedule in published.written.drain(..) {
        schedule.record();
    }
    let retain = move |state: &mut RuntimeState| {
        let origin = state.source_path().map(Path::to_path_buf);
        retain(state);
        // Written to the graph that was playing, to modules this edit
        // kept, after its document was prepared; a relative asset path
        // named from the document that was playing.
        for (module_id, key, value) in &folded {
            let value = audio_assets::rebase_asset_write(
                origin.as_deref(),
                state.source_path(),
                state.names_audio(module_id, key),
                value,
            );
            state.record_authored_control(module_id, key, &value);
        }
        // The edit's own writes are recorded as each applies, after
        // these: one a write here outranked on its sample never applies.
    };
    // The edit's document was planned without the authored writes not yet
    // recorded; those it replaced are forgotten.
    let fence = authored::Fence::open(pending, mirrors.state, Some(id), later);
    let route = |id: &str| port.to(id);
    let committed = mirrors.commit(publisher.mirror(), published, route, false, retain);
    fence.close(&committed.discarded(), &chained, later);
    publisher.ledger().adopted(id, committed);
}

/// Takes `pending`'s outcomes for timed edits into `publisher`'s ledger.
/// The publisher stops waiting for an edit refused: it never lands.
pub(super) fn sync_ledger(publisher: &mut Publisher, pending: &mut PendingLog) {
    let (outcomes, lost) = pending.take_timed();
    let waiting = publisher.timed_id();
    // Once the audio side has sent its last outcome (a render panicked),
    // the edit waiting never lands: settled stopped here too, as the log
    // settles every edit it still knows, since an outcome lost before
    // may have cleared it from the log.
    let stranded = pending.ended() && publisher.timed_landed().is_none();
    for (id, outcome) in outcomes {
        let refused = matches!(outcome, Outcome::Refused(_));
        publisher.ledger().outcome(id, outcome);
        if refused {
            publisher.timed_refused(id);
        }
    }
    if lost {
        publisher.ledger().lost(waiting);
    }
    if let Some(id) = waiting.filter(|_| stranded) {
        let stopped = Outcome::Refused(Refusal::Stopped);
        publisher.ledger().outcome(id, stopped);
        publisher.timed_refused(id);
    }
}

/// Adopts a landed timed edit on the reclaimer thread's cadence, so its
/// document change is recorded within one reclaim interval of it landing,
/// whether or not anything else takes the publisher. Holds the live graph
/// weakly, so the thread never keeps it alive.
pub(super) struct Adopter {
    /// Whether a timed edit waits: checked first, so a tick costs one
    /// atomic load while none does.
    waiting: Arc<AtomicBool>,
    publisher: Weak<Mutex<Publisher>>,
    surfaces: Weak<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    ports: Weak<Mutex<IndexMap<String, ModulePorts>>>,
    state: Weak<Mutex<RuntimeState>>,
    pending: Weak<Mutex<PendingLog>>,
}

impl Adopter {
    /// Adopts and records what is due, if the publisher is free. Called on
    /// the reclaimer thread.
    pub(super) fn tick(&self) {
        let Some(pending) = self.pending.upgrade() else {
            return;
        };
        // An authored write waiting to apply, or applied and not yet
        // recorded, is caught up as a landed edit is.
        let authored = PendingLog::lock(&pending).authoring();
        if !authored && !self.waiting.load(Ordering::Relaxed) {
            return;
        }
        let Some(publisher) = self.publisher.upgrade() else {
            return;
        };
        // Never waits: whoever holds the publisher may adopt it, and the
        // next tick will if not.
        let Ok(mut publisher) = publisher.try_lock() else {
            return;
        };
        if !authored && !publisher.timed_waiting() {
            return;
        }
        let surfaces = self.surfaces.upgrade();
        let ports = self.ports.upgrade();
        let state = self.state.upgrade();
        if let (Some(surfaces), Some(ports), Some(state)) = (surfaces, ports, state) {
            let mirrors = Mirrors {
                surfaces: &surfaces,
                ports: &ports,
                state: &state,
            };
            authored::catch_up(&mut publisher, &pending, mirrors);
        }
    }
}

impl LiveGraph {
    /// What adopts a landed timed edit from the reclaimer thread (see
    /// [`Adopter`]).
    pub(super) fn adopter(&self) -> Adopter {
        Adopter {
            waiting: self.publisher.lock().unwrap().timed_flag(),
            publisher: Arc::downgrade(&self.publisher),
            surfaces: Arc::downgrade(&self.control_surfaces),
            ports: Arc::downgrade(&self.module_ports),
            state: Arc::downgrade(&self.state),
            pending: Arc::downgrade(&self.pending),
        }
    }
}
