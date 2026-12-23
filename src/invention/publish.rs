//! Atomic, allocation-free structural changes to a live graph.
//!
//! Every structural change to a running invention (reload, a script's or
//! agent's edit, a single add/remove/swap/connect/disconnect) goes through
//! one [`Publisher`], in three steps:
//!
//! 1. **Prepare** (control thread, all fallible work): a [`GraphChange`]
//!    builds instances, validates edits, attaches schedulers, and compiles
//!    the complete next topology. Nothing visible changes.
//! 2. **Publish**: the prepared topology goes to the audio thread as one
//!    publication, installed at the start of one block without allocating,
//!    freeing, or locking (see `graph::publication`). The old structures come
//!    back to the control thread to be freed.
//! 3. **Commit** (control thread): the runtime's mirrors (modules,
//!    connections, ports, control surfaces, document) update together; this
//!    cannot fail. Control writes made alongside a change (a reload's
//!    config-as-control updates) are validated in step 1, but a write can
//!    still fail when made if only making it reveals the problem (a sample
//!    that does not load). The caller reports such a write; the published
//!    topology stands.
//!
//! An offline render owns its graph outright: the same prepared change is
//! installed in place, under the graph's lock (see `change::offline`).

use indexmap::IndexMap;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::declared::RequestPort;
use super::graph::{RoutingConnection, SignalGraph};
use super::notes::NoteFeed;
use super::orchestration::ModulePorts;
use super::runtime::{ControlSurfaceInstance, GraphCommandError};
use super::state::RuntimeState;
use super::taps::{OutputTap, TapRegistry};
use crate::control_request::{EventCounter, Outcome, RequestId, RequestSender};
use crate::modules::dac::Settle;
use crate::ModuleRegistry;

mod announce;
mod authored;
mod build;
mod change;
mod commit;
mod contested;
mod count_only;
mod held;
mod offline_chain;
mod offline_timed;
mod pending;
mod policy;
mod publisher;
mod rebind;
mod reclaim;
mod registry;
mod retarget;
mod settle;
#[cfg(test)]
pub(crate) mod tests;
mod timed;
mod timed_chain;
mod timed_status;
pub(crate) mod timed_write;
// No front door submits a condition yet (see docs/control-model.md).
#[cfg_attr(not(test), allow(dead_code))]
mod watch;

pub(crate) use announce::Progress;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use authored::APPLY_WAIT;
#[cfg(test)]
pub(crate) use change::MirrorModule;
pub(crate) use change::{
    edit_offline, edit_offline_adopting, kept_by_swap, BuiltModule, GraphChange, PreparedChange,
    SurfaceMap, TopologyMirror,
};
pub(crate) use commit::Committed;
use commit::{connection_info, Mirrors};
pub(crate) use contested::Contested;
pub(crate) use count_only::count_only_swap;
pub(crate) use offline_chain::keep_offline_authored;
pub(crate) use offline_timed::{
    adopt_offline, queue_offline, queue_offline_adopting, reconcile_offline,
    reconcile_offline_payload, OfflineAdoption, OfflineRetain, QueueRefused,
};
pub(crate) use pending::{Announcement, Authoring, DocumentStep, PendingLog, PendingWrite};
pub(crate) use publisher::{kept_until, Publisher, Refused};
pub(crate) use publisher::{
    BEAT_WATCH_CAPACITY, OUTCOME_QUEUE_CAPACITY, PAYLOAD_RETIRE_HOLD, PENDING_REQUEST_CAPACITY,
    REQUEST_QUEUE_CAPACITY, TIMED_OUTCOME_RESERVE,
};
pub(crate) use reclaim::Reclaimer;
use registry::LiveRegistry;
pub(crate) use retarget::{Recompile, Retarget};
pub(crate) use settle::Settler;
pub(crate) use timed::EditTime;
pub(crate) use timed_status::{
    CancelCause, EditState, EditStatus, Ledger, Touched, LEDGER_CAPACITY,
};
pub(crate) use timed_write::WriteTime;

/// A live graph's publisher together with the runtime mirrors it keeps in
/// step. Cheap to clone; every clone publishes through the same publisher.
#[derive(Clone)]
pub(crate) struct LiveGraph {
    publisher: Arc<Mutex<Publisher>>,
    reclaimer: Arc<Reclaimer>,
    /// Where declared surfaces submit their writes (see [`Self::port`]).
    requests: RequestSender,
    /// Writes declared surfaces submitted, until settled.
    pending: Arc<Mutex<PendingLog>>,
    state: Arc<Mutex<RuntimeState>>,
    control_surfaces: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    module_ports: Arc<Mutex<IndexMap<String, ModulePorts>>>,
    registry: LiveRegistry,
    /// Renders a zero-length block after each change, for a backend that
    /// never renders on its own (see [`crate::NullBackend`]).
    settler: Option<Settler>,
    /// Held across an authored write and its record (see
    /// [`Self::authoring`]).
    authoring: Arc<Mutex<()>>,
    /// The drain's count of tables' ramps that found no room and jumped
    /// (see `control_request::Ramps::crowded`).
    ramps_crowded: Arc<EventCounter>,
    /// The notes the audio thread reports (see `crate::invention::notes`).
    pub(crate) notes: Arc<NoteFeed>,
    /// The output taps views hold open (see `crate::invention::taps`).
    pub(crate) taps: Arc<TapRegistry>,
}

/// A change against the topology `publisher` last published, its edits
/// building against `directory`, the live graph's control surfaces.
fn change_against(
    publisher: &Publisher,
    directory: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    requests: &RequestSender,
) -> GraphChange {
    let mut change = GraphChange::new(
        publisher.generation(),
        publisher.mirror().clone(),
        directory,
        publisher.block_size(),
    );
    // Orders conditions watched through, once none waits (see `change::order`).
    if requests.watch_slots().taken() == 0 {
        change.forget_orders();
    }
    change
}

/// Whether more publications than the retire ring holds wait to be freed
/// (see [`LiveGraph::backlogged`]).
fn backlogged(publisher: &Publisher, reclaimer: &Reclaimer) -> bool {
    let unfreed = publisher.generation() - reclaimer.freed();
    unfreed > publisher::RETIRE_CAPACITY as u64
}

impl LiveGraph {
    /// Links `graph`, which is about to move to the audio thread, to a new
    /// publisher keeping the given runtime mirrors, with edits building
    /// modules against `registry` until a commit adopts another. With
    /// `settle`, every change (a control request, a publication, an input
    /// write) is taken up by a zero-length block before the call making it
    /// returns.
    pub(crate) fn link(
        graph: &mut SignalGraph,
        state: Arc<Mutex<RuntimeState>>,
        control_surfaces: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
        module_ports: Arc<Mutex<IndexMap<String, ModulePorts>>>,
        registry: Arc<ModuleRegistry>,
        settle: Option<Settle>,
    ) -> Self {
        let (publisher, ends) = Publisher::link(graph);
        let ramps_crowded = graph.requests.as_ref().map_or_else(Arc::default, |drain| {
            Arc::clone(drain.watches.ramps.crowded())
        });
        let publisher = Arc::new(Mutex::new(publisher));
        let reclaimer = Arc::new(Reclaimer::new(ends.retired, ends.payloads));
        // Whoever drops the graph closes the publisher to submissions first
        // (see `Publisher::close`).
        if let Some(drain) = graph.requests.as_mut() {
            let publisher = Arc::downgrade(&publisher);
            drain.on_drop = Some(Box::new(move || {
                if let Some(publisher) = publisher.upgrade() {
                    let mut publisher = publisher.lock().unwrap_or_else(PoisonError::into_inner);
                    publisher.close();
                }
            }));
        }
        let settler = settle.map(|render| {
            // No block will free room in a store whose requests wait for
            // samples that never come, so the drain refuses rather than
            // leave a request queued (see `graph::requests`).
            if let Some(drain) = graph.requests.as_mut() {
                drain.clockless = true;
            }
            Settler {
                publisher: Arc::downgrade(&publisher),
                render,
                reclaimer: Arc::clone(&reclaimer),
            }
        });
        let transport = ends.requests.transport();
        let live = Self {
            publisher,
            reclaimer,
            requests: ends.requests,
            pending: Arc::new(Mutex::new(PendingLog::new(ends.outcomes, transport))),
            state,
            control_surfaces,
            module_ports,
            registry: LiveRegistry::new(registry),
            settler,
            authoring: Arc::default(),
            ramps_crowded,
            notes: ends.notes,
            taps: ends.taps,
        };
        // Every module the graph starts with runs from here on.
        let port = live.port();
        for (id, surface) in live.control_surfaces.lock().unwrap().iter() {
            if let Some(instance) = graph.modules.get_mut(id) {
                surface.bind(port.to(id), instance.module_mut());
            }
        }
        // Bound, they play the schedules they were built with.
        live.publisher.lock().unwrap().fit_table_ramps(graph);
        live
    }

    /// How many tables' ramps found no room in the drain and jumped to
    /// their values since the graph went live: past the room's limit (see
    /// `control_request::RampRoom`), or while the room could not grow yet.
    pub(crate) fn table_ramp_jumps(&self) -> u64 {
        u64::from(self.ramps_crowded.count())
    }

    /// The registry edits build modules against now: the latest one a
    /// commit adopted (see [`Self::commit_adopting`]).
    pub(crate) fn registry(&self) -> Arc<ModuleRegistry> {
        self.registry.current()
    }

    /// Starts freeing retired publications on a control thread every
    /// [`reclaim::RECLAIM_INTERVAL`], so a removed module (a sink finalizing
    /// its file, say) is dropped promptly rather than at the next change.
    /// The same cadence adopts a timed edit once it lands (see `timed`), and
    /// queues the note offs the request channel holds for want of room
    /// (see `held`).
    /// The thread ends once every clone of this graph is gone.
    ///
    /// # Errors
    ///
    /// The operating system's refusal when no thread could start.
    pub(crate) fn start_reclaimer(&self) -> std::io::Result<()> {
        let (adopter, held) = (self.adopter(), self.held_flush());
        Reclaimer::spawn(&self.reclaimer, move || {
            adopter.tick();
            held.tick();
        })
    }

    /// Frees retired publications now, on the calling thread.
    pub(crate) fn reclaim(&self) -> usize {
        self.reclaimer.reclaim()
    }

    /// Whether one more edit could stall without a reclaimer thread. Edits
    /// queue rather than fold, and each install retires a publication onto
    /// a ring only a reclaim empties; with no thread, only changes and
    /// control writes reclaim. So a burst of edits beyond what the ring and
    /// the audio side's one held retirement take would leave the last of
    /// them, and every request behind it, queued until some later change.
    /// Refusing it instead (`QueueFull`, to retry) keeps every queued edit
    /// installable as far as publication retirements go; payload
    /// retirements ahead of an edit still wait for the next change's or
    /// write's reclaim without a thread. Reads counters only: every commit
    /// reclaims just before it locks the publisher, since what a reclaim
    /// frees must not drop under the lock.
    fn backlogged(&self, publisher: &Publisher) -> bool {
        backlogged(publisher, &self.reclaimer)
    }

    /// Serializes authored writes, each held from making the write to
    /// recording it, so the last recorded is the last made: what plays (the
    /// last made, and of the writes a timed edit keeps, the last chained)
    /// is what the document records. Taken before any other lock, never
    /// under one; control threads only.
    pub(crate) fn authoring(&self) -> std::sync::MutexGuard<'_, ()> {
        let authoring = self.authoring.lock();
        authoring.unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Publications made so far. A change prepared from state read before
    /// this generation moved is refused when it publishes.
    pub(crate) fn generation(&self) -> u64 {
        self.lock().generation()
    }

    /// The retained document's authored epoch, every authored write
    /// applied so far recorded (see `RuntimeState::authored_epoch`).
    pub(crate) fn authored_epoch(&self) -> u64 {
        let publisher = self.lock();
        let epoch = self.state.lock().unwrap().authored_epoch;
        drop(publisher);
        epoch
    }

    /// Runs `edit` on the runtime state under the publisher, once every
    /// landed timed edit is adopted, publishing nothing and cancelling
    /// nothing: for a change to the retained document alone, such as where
    /// modules sit on the canvas.
    pub(crate) fn edit_document<R>(&self, edit: impl FnOnce(&mut RuntimeState) -> R) -> R {
        let publisher = self.lock();
        let result = edit(&mut self.state.lock().unwrap());
        drop(publisher);
        result
    }

    /// What the retained document calls module `id`, if it names it.
    pub(crate) fn module_name(&self, id: &str) -> Option<String> {
        let publisher = self.lock();
        let state = self.state.lock().unwrap();
        let spec = (state.document.as_ref())
            .and_then(|document| document.modules.iter().find(|spec| spec.id == id));
        let name = spec.and_then(|spec| spec.name.clone());
        drop(state);
        drop(publisher);
        name
    }

    /// The retained document and its authored epoch, read together under
    /// the publisher, every authored write applied so far recorded: no
    /// write is recorded between the two.
    pub(crate) fn document_with_epoch(&self) -> (Option<crate::Invention>, u64) {
        let publisher = self.lock();
        let state = self.state.lock().unwrap();
        let read = (state.document(), state.authored_epoch);
        drop(state);
        drop(publisher);
        read
    }

    /// Every module's timeline context as of the latest publication, by
    /// module id (see `crate::invention::timelines`).
    pub(crate) fn timelines(&self) -> HashMap<String, crate::TimelineContext> {
        let publisher = self.lock();
        let mirror = publisher.mirror();
        mirror
            .modules
            .keys()
            .filter_map(|id| Some((id.clone(), mirror.timeline_of(id)?)))
            .collect()
    }

    /// Module `id`'s timeline context as of the latest publication.
    pub(crate) fn timeline_of(&self, id: &str) -> Option<crate::TimelineContext> {
        self.lock().mirror().timeline_of(id)
    }

    /// Opens a tap on `ports` of `module_id` (its audio when none are
    /// named) as last published: see [`TapRegistry::open`].
    pub(crate) fn tap_output(
        &self,
        module_id: &str,
        ports: &[&str],
    ) -> Result<OutputTap, GraphCommandError> {
        let publisher = self.lock();
        self.taps.open(publisher.mirror(), module_id, ports)
    }

    /// The shared publisher, for observation in tests.
    #[cfg(test)]
    pub(crate) fn publisher(&self) -> &Arc<Mutex<Publisher>> {
        &self.publisher
    }

    /// Starts preparing a change against the current topology, first freeing
    /// whatever the audio thread has retired. The change is stale once any
    /// other change publishes; [`Self::edit`] rules that out for a change
    /// small enough to prepare under the publisher's lock.
    pub(crate) fn begin(&self) -> GraphChange {
        self.reclaim();
        let publisher = self.lock();
        self.change_on(&publisher)
    }

    fn change_on(&self, publisher: &Publisher) -> GraphChange {
        change_against(publisher, self.control_surfaces.clone(), &self.requests)
    }

    /// Control writes submitted and not yet applied (or refused), oldest
    /// first, each with its request. Reads return applied values; this is
    /// what is still pending.
    pub(crate) fn pending_requests(&self) -> Vec<(RequestId, PendingWrite)> {
        self.pending.lock().unwrap().pending()
    }

    /// [`Self::pending_requests`]' writes alone.
    #[cfg(test)]
    pub(crate) fn pending_writes(&self) -> Vec<PendingWrite> {
        let requests = self.pending_requests().into_iter();
        requests.map(|(_, write)| write).collect()
    }

    /// What became of each request since the last call, oldest first, and
    /// how many outcomes were lost meanwhile.
    // Only tests read outcomes in bulk; front doors ask for a request's
    // (`Self::progress`) or for announcements.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn take_outcomes(&self) -> (Vec<(RequestId, Outcome)>, u64) {
        self.pending.lock().unwrap().take_outcomes()
    }

    /// The session's log of applied control requests (see
    /// [`crate::invention::request_log`]), with the block size it was
    /// played at.
    pub(crate) fn request_log(&self) -> crate::RequestLog {
        let block_size = self.publisher.lock().unwrap().block_size();
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        crate::RequestLog {
            block_size,
            ..pending.request_log()
        }
    }

    /// Counts a write that reached the graph without a request, so a
    /// replay of the log cannot reproduce it.
    pub(crate) fn note_unlogged(&self) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unlogged();
    }

    /// The request queue declared surfaces submit to, for any module.
    fn port(&self) -> RequestPort {
        RequestPort {
            publisher: Arc::downgrade(&self.publisher),
            requests: self.requests.clone(),
            pending: self.pending.clone(),
            module_id: String::new(),
            settler: self.settler.clone(),
            retarget: Retarget::new(&self.control_surfaces, &self.reclaimer, &self.requests),
            reclaimer: Arc::clone(&self.reclaimer),
        }
    }

    /// Queues a direct write to a module's input port for the next block.
    ///
    /// The module and port are resolved here, against the publisher's
    /// mirror, so an unknown module or port fails at once with
    /// [`GraphCommandError::UnknownModule`] or
    /// [`GraphCommandError::InvalidPort`]. Fails with
    /// [`GraphCommandError::QueueFull`] when the audio thread has not drained
    /// earlier writes, and with [`GraphCommandError::AudioThreadStopped`] when
    /// it is gone.
    ///
    /// Takes the publisher briefly, so a write may wait for an [`Self::edit`]
    /// to attach and compile its change. The write is queued before the
    /// publisher is released, so it reaches the audio thread before any
    /// publication made after it (see `graph::publication::AudioLink`).
    pub(crate) fn write_input(
        &self,
        module_id: &str,
        port: &str,
        value: f32,
    ) -> Result<(), GraphCommandError> {
        let mut publisher = self.lock();
        let write = publisher.input_write(module_id, port, value)?;
        publisher.queue_input(write)?;
        drop(publisher);
        self.note_unlogged();
        self.settle();
        Ok(())
    }

    /// Removes a module and its connections; a missing module is a no-op.
    pub(crate) fn remove_module(&self, id: &str) -> Result<Committed, GraphCommandError> {
        self.edit(|change| {
            change.remove(id);
            Ok(())
        })
    }

    /// Connects two ports after validating both ends.
    pub(crate) fn connect(&self, edge: RoutingConnection) -> Result<(), GraphCommandError> {
        self.edit(|change| change.connect(edge)).map(drop)
    }

    /// Removes a connection; a missing connection is a no-op.
    pub(crate) fn disconnect(&self, edge: RoutingConnection) -> Result<(), GraphCommandError> {
        self.edit(|change| {
            change.disconnect(edge);
            Ok(())
        })
        .map(drop)
    }
}

/// An edge from string endpoints.
pub(crate) fn edge(from: &str, from_port: &str, to: &str, to_port: &str) -> RoutingConnection {
    RoutingConnection {
        from_module: from.to_string(),
        from_port: from_port.to_string(),
        to_module: to.to_string(),
        to_port: to_port.to_string(),
    }
}
