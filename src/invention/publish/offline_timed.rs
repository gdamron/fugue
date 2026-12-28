//! A structural edit timed on an offline render: prepared and checked now,
//! against the graph that is playing, as an untimed edit is (see
//! `change::offline`), then queued through the render's own request queue
//! with a `when`, so it lands where a live graph's timed edit lands (see
//! `timed`, `graph::offline_edits`), by the same rule and the same drain.
//! What it changes in the runtime's mirrors and document is committed as
//! it is adopted: as the render's next control call settles it, once it
//! has landed.

use std::any::Any;
use std::sync::{Arc, Mutex, Weak};

use indexmap::{IndexMap, IndexSet};

use super::change::{
    commit_offline, own_touched, payload_to_carried, prepare_offline, OfflinePrepared,
};
use super::offline_chain::{resolve_offline_chain, submit_offline_chain, OfflineChained};
use super::publisher::Retain;
use super::timed::{edit_when, refuse_followed, refuse_untimable, Landing};
use super::timed_chain::{lists, touches};
use super::{CancelCause, EditTime, GraphChange, Mirrors, PreparedChange, TopologyMirror, Touched};
use crate::control_request::{QueueFull, Request, RequestId};
use crate::invention::graph::ended::EndGates;
use crate::invention::graph::{Fate, SignalGraph, WaitingEdit, TIMED_EDIT_MODULE};
use crate::invention::orchestration::ModulePorts;
use crate::invention::piece_controls::PieceDeclared;
use crate::invention::runtime::{ControlSurfaceInstance, GraphCommandError};
use crate::invention::state::RuntimeState;
use crate::modules::control_scheduler::SurfaceDirectory;
use crate::payload::Payload;
use crate::ControlValue;
use crate::InventionHandles;

/// The runtime mirrors a timed offline edit commits to as it is adopted:
/// the control-surface directory, module ports and runtime state, and the
/// handles of the modules it builds.
#[derive(Clone, Copy)]
pub(crate) struct OfflineTargets<'a> {
    pub(crate) surfaces: &'a SurfaceDirectory,
    pub(crate) ports: &'a Arc<Mutex<IndexMap<String, ModulePorts>>>,
    pub(crate) state: &'a Arc<Mutex<RuntimeState>>,
    pub(crate) handles: &'a Arc<Mutex<InventionHandles>>,
}

/// What adopting a timed offline edit commits, and where: the mirrors are
/// held weakly, so an edit waiting keeps no render's runtime alive.
pub(crate) struct OfflineAdoption {
    /// The change, its publication queued.
    prepared: PreparedChange,
    /// The modules running as it was prepared, in order.
    previous: IndexSet<String>,
    surfaces: Weak<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    ports: Weak<Mutex<IndexMap<String, ModulePorts>>>,
    state: Weak<Mutex<RuntimeState>>,
    handles: Weak<Mutex<InventionHandles>>,
    /// What a reload adopts as it lands, in place of the document's own
    /// steps: its document and the configs it refreshes.
    retain: Option<Retain>,
}

impl OfflineAdoption {
    /// What the edit does to module `module_id` as a write to its control
    /// `key` meets it (see [`TopologyMirror::touched`]).
    ///
    /// `own` is the piece's own controls, when the module is where they
    /// play, and `chained` what the edit writes as it lands.
    fn touches(
        &self,
        (module_id, key): (&str, &str),
        own: Option<&PieceDeclared>,
        chained: &[(String, String)],
    ) -> Option<Touched> {
        let (mirror, built) = (&self.prepared.mirror, &self.prepared.built);
        if let Some(own) = own {
            let edit = (mirror, built, self.prepared.piece.as_ref());
            return own_touched((own, key), edit, chained);
        }
        if !self.previous.contains(module_id) {
            return None;
        }
        mirror.touched(built, (module_id, key))
    }

    /// Whether a schedule write to `module_id`, resolved against the graph
    /// playing to write `targets`, races the edit, as on a live graph (see
    /// `Publisher::timed_races`).
    pub(crate) fn races(&self, module_id: &str, targets: &[String]) -> bool {
        self.prepared.packed.races(module_id, targets)
    }
}

/// Why a timed edit on an offline render was refused, with nothing queued:
/// as preparing it refused it, as an untimed edit would be, or as queueing
/// it did.
pub(crate) enum QueueRefused {
    Prepare(GraphCommandError),
    Queue(GraphCommandError),
}

/// Queues the change `edit` makes to an offline render's `graph` to land
/// at `time`, refused once `ttl` samples pass first, and returns its
/// request's id. Its `writes` (module, control, value) to modules it keeps
/// play from the sample it lands on (see `offline_chain`). It is adopted
/// into `targets` once it lands (see [`adopt_offline`]). Build its modules
/// before calling, so builds stay outside the graph's lock.
///
/// Refused with nothing queued as an untimed edit is (`Prepare`), and as a
/// live graph's timed edit is (`Queue`): when it adds or removes a code or
/// agent module, `time` names a clock or module that is not there, a write
/// cannot be timed or does not fit its control, another timed edit waits,
/// it changes no structure (`ControlError`), the queue is full, or a timed
/// edit the render landed has yet to be adopted (`TopologyMoved`). What a
/// refused change built drops off the lock.
pub(crate) fn queue_offline(
    graph: &Arc<Mutex<SignalGraph>>,
    targets: OfflineTargets<'_>,
    time: EditTime<'_>,
    ttl: Option<u64>,
    writes: &[(String, String, ControlValue)],
    edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
) -> Result<RequestId, QueueRefused> {
    let edit = |change: &mut GraphChange| edit(change).map(|()| writes.to_vec());
    queue_offline_adopting(graph, targets, (time, ttl), None, edit)
}

/// [`queue_offline`] for a change whose `edit` returns its writes, checked
/// against the graph it leaves, and, given `retain`, adopts it as it lands
/// in place of the document's own steps, as a live graph's timed reload
/// retains its document (see `LiveGraph::commit_built_when`).
pub(crate) fn queue_offline_adopting(
    graph: &Arc<Mutex<SignalGraph>>,
    targets: OfflineTargets<'_>,
    (time, ttl): (EditTime<'_>, Option<u64>),
    retain: Option<Retain>,
    edit: impl FnOnce(&mut GraphChange) -> Result<Vec<Write>, GraphCommandError>,
) -> Result<RequestId, QueueRefused> {
    let mut locked = graph.lock().unwrap();
    // Not retried: its one caller, the render engine, settles first, and
    // renders on the same thread, so none lands in between.
    if locked.offline_edit_landed() {
        drop(locked);
        return Err(QueueRefused::Queue(GraphCommandError::TopologyMoved));
    }
    let running = TopologyMirror::of(&locked.modules, &locked.edges);
    let mut writes = Vec::new();
    let edit = |change: &mut GraphChange| edit(change).map(|staged| writes = staged);
    let (prepared, discarded) = prepare_offline(&mut locked, targets.surfaces, edit);
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            drop(locked);
            drop(discarded);
            return Err(QueueRefused::Prepare(error));
        }
    };
    // A change adopting its own document has its writes in it.
    let writes = (&writes[..], retain.is_none());
    let resolved = resolve_offline(
        &locked,
        &running,
        prepared.as_ref(),
        targets,
        (time, writes),
    );
    let queued = match (resolved, prepared) {
        (Ok((landing, chain)), Some(prepared)) => {
            let timed = TimedEdit {
                landing,
                ttl,
                chain,
                retain,
            };
            submit(&mut locked, prepared, timed, targets)
        }
        (Ok(_), None) => unreachable!("a change of no structure was refused"),
        (Err(error), change) => Err(Unqueued::new(error, change)),
    };
    drop(locked);
    drop(discarded);
    // A refused change drops here, off the lock.
    queued.map_err(|refused| QueueRefused::Queue(refused.error))
}

/// Checks `prepared` and resolves when it lands and what it writes then,
/// queueing nothing. Refuses in the order a live graph does (see
/// `LiveGraph::commit_built_when`).
fn resolve_offline(
    locked: &SignalGraph,
    running: &TopologyMirror,
    prepared: Option<&OfflinePrepared>,
    targets: OfflineTargets<'_>,
    (time, writes): (EditTime<'_>, (&[Write], bool)),
) -> Result<(Landing, Vec<OfflineChained>), GraphCommandError> {
    if let Some(prepared) = prepared {
        refuse_followed(&targets.state.lock().unwrap(), running, &prepared.prepared)?;
    }
    let landing = edit_when(running, time)?;
    let chain = resolve_offline_chain(locked, targets.surfaces, writes)?;
    let waits = (locked.offline.as_ref()).is_some_and(|offline| offline.edits.waiting().is_some());
    refuse_untimable(waits, prepared.is_some())?;
    Ok((landing, chain))
}

/// A control write a timed edit makes to a module it keeps as it lands.
type Write = (String, String, ControlValue);

/// How a prepared change is queued as a timed edit.
struct TimedEdit {
    landing: Landing,
    /// How many samples it may wait.
    ttl: Option<u64>,
    /// Its writes to modules it keeps.
    chain: Vec<OfflineChained>,
    retain: Option<Retain>,
}

/// Why a change was not queued, with what was built for it, to drop off
/// the graph's lock.
struct Unqueued {
    error: GraphCommandError,
    _unsent: Box<dyn Any>,
}

impl Unqueued {
    fn new(error: GraphCommandError, unsent: impl Any) -> Self {
        let _unsent = Box::new(unsent);
        Self { error, _unsent }
    }
}

/// Submits `change` as a timed edit request on `locked`'s queue, after the
/// chain of writes waiting on it, and waits on it.
fn submit(
    locked: &mut SignalGraph,
    change: OfflinePrepared,
    timed: TimedEdit,
    targets: OfflineTargets<'_>,
) -> Result<RequestId, Unqueued> {
    let (replaces, generation) = (locked.request_generation(), locked.offline_edits + 1);
    let Some(offline) = locked.offline.as_mut() else {
        return Err(Unqueued::new(GraphCommandError::AudioThreadStopped, change));
    };
    if !offline.sender.has_room_for(timed.chain.len() as u64 + 1) {
        return Err(Unqueued::new(GraphCommandError::QueueFull, change));
    }
    let id = offline.sender.take_id();
    // Queued ahead of the edit, so the render has them waiting as it lands.
    let chained = match submit_offline_chain(offline, id, timed.chain) {
        Ok(chained) => chained,
        Err(error) => return Err(Unqueued::new(error, change)),
    };
    let OfflinePrepared {
        mut publication,
        prepared,
        previous,
    } = change;
    let fate = Fate::default();
    publication.generation = generation;
    publication.fate = Some(fate.guard());
    let modules = prepared.mirror.modules.iter();
    let gates = EndGates::of(modules.map(|(id, module)| (id, &module.ports.outputs[..])));
    let mut request = Request::edit(replaces, Payload::owned(publication));
    request.target.module_idx = TIMED_EDIT_MODULE;
    request.when = timed.landing.when;
    request.ttl = timed.ttl;
    // The queue had room under the graph's lock, which every submission
    // to it takes.
    if let Err(QueueFull(request)) = offline.sender.submit_as(id, request) {
        offline.sender.cancelled(id);
        let unsent = (request, prepared);
        return Err(Unqueued::new(GraphCommandError::QueueFull, unsent));
    }
    let carried = prepared.carried();
    let edit = WaitingEdit {
        id,
        fate,
        adoption: OfflineAdoption {
            prepared,
            previous,
            surfaces: Arc::downgrade(targets.surfaces),
            ports: Arc::downgrade(targets.ports),
            state: Arc::downgrade(targets.state),
            handles: Arc::downgrade(targets.handles),
            retain: timed.retain,
        },
        replaces,
        chained,
    };
    let Landing { sample, beat, .. } = timed.landing;
    offline.edits.queued(edit, gates, (sample, beat));
    offline.edits.ledger.carries(id, carried);
    Ok(id)
}

/// Adopts `landed`, a timed edit an offline render's `graph` landed:
/// commits the runtime's mirrors and document to it, as an untimed edit
/// commits as it installs, records the schedules it handed over, takes
/// its built modules' handles, and records it adopted. Returns the modules
/// whose controls it discarded (see `Committed::discarded`). Control
/// thread, off the graph's lock.
pub(crate) fn adopt_offline(graph: &Arc<Mutex<SignalGraph>>, landed: WaitingEdit) -> Vec<String> {
    let WaitingEdit { id, adoption, .. } = landed;
    let OfflineAdoption {
        prepared,
        previous,
        surfaces,
        ports,
        state,
        handles,
        retain,
    } = adoption;
    let (Some(surfaces), Some(ports), Some(state)) =
        (surfaces.upgrade(), ports.upgrade(), state.upgrade())
    else {
        return Vec::new();
    };
    // Under the graph's lock, as an untimed edit commits (see
    // `edit_offline`), so a write checking its route under it reaches the
    // module its surface belongs to.
    let mut locked = graph.lock().unwrap();
    let mirrors = Mirrors {
        surfaces: &surfaces,
        ports: &ports,
        state: &state,
    };
    let mut committed = commit_offline(graph, previous, prepared, mirrors, retain);
    let built = std::mem::take(&mut committed.handles);
    if let Some(handles) = handles.upgrade() {
        let mut handles = handles.lock().unwrap();
        for id in &committed.stopped {
            handles.remove_prefix(&format!("{id}."));
        }
        handles.merge(InventionHandles::new(built));
    }
    // Authorship goes only with the modules whose controls went; one
    // taking over its instance plays on with what was written to it.
    let stopped = committed.discarded();
    if let Some(offline) = locked.offline.as_mut() {
        offline.edits.ledger.adopted(id, committed);
    }
    stopped
}

/// Cancels the timed edit waiting on an offline render's `graph` when it
/// rebuilds or removes `module_id`, whose control `key` an authored write
/// just set, or writes that control as it lands, unless the write is
/// `spared` (kept over it, or lost): the write is kept, as on a live graph.
/// Control thread.
pub(crate) fn reconcile_offline(
    graph: &Mutex<SignalGraph>,
    (module_id, key): (&str, &str),
    spared: bool,
) {
    let mut locked = graph.lock().unwrap();
    let own = (locked.modules.get(module_id))
        .and_then(|playing| playing.module().piece_controls())
        .map(|piece| piece.declared().clone());
    let Some(offline) = locked.offline.as_mut() else {
        return;
    };
    offline.settle();
    let touches = (offline.edits.waiting()).and_then(|edit| {
        let chains = lists(&edit.chained, (module_id, key));
        let replaces = (edit.adoption).touches((module_id, key), own.as_deref(), &edit.chained);
        touches(replaces, chains, spared)
    });
    if let Some(touches) = touches {
        offline.cancel_edit(|| CancelCause::authored_write((module_id, key), touches));
    }
}

/// Cancels the timed edit waiting on an offline render's `graph` when it
/// takes over a module's instance and a timed authored write to its payload
/// `control` (module, control) was just queued, as on a live graph (see
/// `LiveGraph::reconcile_timed_payload`). Control thread.
pub(crate) fn reconcile_offline_payload(graph: &Mutex<SignalGraph>, control: (&str, &str)) {
    let mut locked = graph.lock().unwrap();
    let Some(offline) = locked.offline.as_mut() else {
        return;
    };
    offline.settle();
    let waiting = offline.edits.waiting();
    if waiting.is_some_and(|edit| payload_to_carried(&edit.adoption.prepared.built, control)) {
        offline.cancel_edit(|| CancelCause::authored_write(control, Touched::Rebuilt));
    }
}
