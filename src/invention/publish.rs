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
//! Offline render owns its graph outright and keeps applying edits directly.

use indexmap::IndexMap;
use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use super::declared::RequestPort;
use super::graph::{RoutingConnection, SignalGraph, MAX_INSTALLS_PER_BLOCK};
use super::notes::NoteFeed;
use super::orchestration::ModulePorts;
use super::runtime::{ControlSurfaceInstance, GraphCommandError};
use super::state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState};
use super::taps::{OutputTap, TapRegistry};
use crate::control_request::{EventCounter, Outcome, RequestId, RequestSender};
use crate::modules::dac::Settle;
use crate::ModuleRegistry;

mod announce;
mod authored;
mod change;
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
#[cfg(test)]
pub(crate) mod tests;
mod timed;
mod timed_chain;
mod timed_status;
mod timed_swap;
pub(crate) mod timed_write;
// Submitted to by timed control writes, still to come.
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
pub(crate) use retarget::Retarget;
pub(crate) use timed::EditTime;
pub(crate) use timed_status::{
    CancelCause, EditState, EditStatus, Ledger, Touched, LEDGER_CAPACITY,
};
pub(crate) use timed_write::WriteTime;

/// How many times an edit that builds a module ([`LiveGraph::add_module`],
/// [`LiveGraph::swap_module`]) builds it when commits keep adopting new
/// registries underneath it.
const BUILD_ATTEMPTS: usize = 3;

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

/// Settles a live graph whose backend never renders on its own, so that
/// each settle takes up every change made before it:
///
/// - under the publisher, so every edit and request submitted so far is
///   in the queue, in the order they were submitted;
/// - then under the backend's render lock, it frees what earlier blocks
///   retired, leaving the retire ring room to install a waiting
///   publication and the request drain room for payloads, and renders a
///   zero-length block.
///
/// Lock order: publisher, then render. Nothing holding the render lock
/// takes the publisher.
#[derive(Clone)]
pub(crate) struct Settler {
    publisher: Weak<Mutex<Publisher>>,
    render: Settle,
    reclaimer: Arc<Reclaimer>,
}

/// Zero-length blocks one settle renders at most: enough to install a full
/// queue of edits, a bounded number a block, and then take up the requests
/// behind the last of them.
const MAX_SETTLE_BLOCKS: usize = (publisher::REQUEST_QUEUE_CAPACITY + publisher::EDIT_RESERVE)
    .div_ceil(MAX_INSTALLS_PER_BLOCK)
    + 1;

/// Zero-length blocks one settle renders at most after that, so the
/// reserved requests queued, and those the request channel held for want
/// of room, are taken: each block takes a budget's worth.
const HELD_SETTLE_BLOCKS: usize = (publisher::QUEUE_SLOTS
    + crate::control_request::BACKLOG_CAPACITY)
    .div_ceil(publisher::REQUEST_QUEUE_CAPACITY);

impl Settler {
    /// Call it with no lock held, never from inside a render.
    ///
    /// Renders until every edit published so far has installed: a block
    /// installs a bounded number, so a burst of edits from several threads
    /// can take a few. One block that installs them all also takes up the
    /// requests queued, as many as its budget, and only a burst of reserved
    /// ones (note offs), which may take any slot, can outnumber it, the rest
    /// taken in the blocks after; after several, one more takes up the
    /// requests behind the last install. Then, while reserved requests wait
    /// in the queue or the channel holds them for want of room, it renders
    /// until they have all been taken.
    pub(crate) fn settle(&self) {
        // Most retirements are freed here, off both locks.
        self.reclaimer.reclaim();
        let Some(publisher) = self.publisher.upgrade() else {
            return;
        };
        let publisher = publisher.lock().unwrap();
        let published = publisher.generation();
        let block = || {
            self.render.settle(|| {
                self.reclaimer.reclaim();
            })
        };
        // A render that panics fails its graph, which refuses every later
        // submission: the publisher is released before the panic goes on,
        // so it is not poisoned and those submissions can be refused.
        let settled = catch_unwind(AssertUnwindSafe(|| {
            for blocks in 1..=MAX_SETTLE_BLOCKS {
                if !block() {
                    return;
                }
                if publisher.applied() >= published {
                    if blocks > 1 {
                        block();
                    }
                    for _ in 0..HELD_SETTLE_BLOCKS {
                        let held = !publisher.flush_held();
                        if !held && !publisher.reserved_waiting() || !block() {
                            return;
                        }
                    }
                    return;
                }
            }
        }));
        drop(publisher);
        if let Err(panic) = settled {
            resume_unwind(panic);
        }
    }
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

/// The runtime's mirrors of the graph a commit updates: control surfaces,
/// module ports and the state.
type Mirrors<'a> = (
    &'a Mutex<IndexMap<String, ControlSurfaceInstance>>,
    &'a Mutex<IndexMap<String, ModulePorts>>,
    &'a Mutex<RuntimeState>,
);

/// What a committed change did, for the caller's follow-up work.
#[derive(Default)]
pub(crate) struct Committed {
    /// Handles of the modules the change built, keyed `<module_id>.<name>`.
    pub(crate) handles: HashMap<String, Arc<dyn Any + Send + Sync>>,
    /// Modules the change built (added or replaced), in build order.
    pub(crate) started: Vec<RuntimeModuleInfo>,
    /// Modules the change removed or replaced.
    pub(crate) stopped: Vec<String>,
    /// Modules the change replaced with an instance taking over the one it
    /// replaced (see [`GraphChange::upsert_carried`]), in build order.
    pub(crate) carried: Vec<String>,
    /// Its caller's writes to modules it kept that a timed authored write
    /// contests, recorded as they apply (see [`Contested`]).
    pub(crate) contested: Contested,
}

impl Committed {
    /// The modules whose controls went with the instance it stopped: those
    /// removed or replaced, but not those taking over the instance they
    /// replace, whose controls play on (and whose waiting writes apply).
    pub(crate) fn discarded(&self) -> Vec<String> {
        let carried = |id: &&String| self.carried.contains(id);
        self.stopped
            .iter()
            .filter(|id| !carried(id))
            .cloned()
            .collect()
    }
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

    /// Loads every recording of the piece's `"as_needed"` sample
    /// instruments before a change that could bring more of them into reach
    /// (see `crate::invention::sample_loading`), with no lock held. What
    /// did not load refuses the change unless it settles those instruments
    /// ([`LoadedAhead::check`]).
    pub(crate) fn load_ahead(&self) -> LoadedAhead {
        LoadedAhead(crate::invention::sample_loading::before_change(&self.state))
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
    // Reported to clients once the front doors submit requests themselves.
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

    /// Takes up every change made so far with a zero-length block, when the
    /// backend never renders on its own. Call it with no lock held.
    fn settle(&self) {
        if let Some(settler) = &self.settler {
            settler.settle();
            // What the settle landed is adopted at once.
            drop(self.lock());
        }
    }

    /// Publishes a prepared change and commits the runtime mirrors together.
    /// Fails with nothing changed when another change published since
    /// [`Self::begin`] ([`GraphCommandError::TopologyMoved`]), an empty
    /// change included, or the audio thread is gone. An empty change that
    /// is still current publishes nothing.
    // Live callers retain state with the change through `commit_with`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn commit(&self, prepared: PreparedChange) -> Result<Committed, GraphCommandError> {
        self.commit_with(prepared, |_| {})
    }

    /// [`Self::commit`], then `retain` on the runtime state in the same step,
    /// before the publisher is released: whatever `retain` records (a
    /// reload's document, say) lands with the change it describes, and no
    /// other edit can commit in between. `retain` runs only when the change
    /// commits, an empty change included.
    pub(crate) fn commit_with(
        &self,
        prepared: PreparedChange,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Result<Committed, GraphCommandError> {
        self.reclaim();
        self.commit_locked(self.lock(), prepared, Some(retain))
    }

    /// [`Self::commit_with`], also adopting `registry`, when given, as the
    /// registry later edits build against, in the same step. An edit that
    /// built a module against the previous registry and has yet to commit is
    /// refused and builds it again (see [`Self::add_module`]), so no edit
    /// commits an instance of a superseded definition. Adopted only when the
    /// change commits, an empty change included.
    pub(crate) fn commit_adopting(
        &self,
        prepared: PreparedChange,
        registry: Option<Arc<ModuleRegistry>>,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Result<Committed, GraphCommandError> {
        let mut superseded = None;
        self.reclaim();
        let publisher = self.lock();
        // `retain` runs only when the change commits, under the publisher.
        let result = self.commit_locked(
            publisher,
            prepared,
            Some(|state: &mut RuntimeState| {
                superseded = registry.map(|registry| self.registry.replace(registry));
                retain(state);
            }),
        );
        // The previous registry drops off the publisher's lock.
        drop(superseded);
        result
    }

    /// Prepares and publishes one change while holding the publisher, so no
    /// other change can publish in between and it never goes stale. `edit`
    /// applies the change's edits; build modules before calling, so builds
    /// stay outside the lock.
    pub(crate) fn edit(
        &self,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        self.edit_against(None, edit)
    }

    /// [`Self::edit`] for an edit adding modules built against `built_with`:
    /// refused with [`GraphCommandError::TopologyMoved`], before `edit`
    /// runs, when a commit has adopted another registry since.
    fn edit_against(
        &self,
        built_with: Option<&Arc<ModuleRegistry>>,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        let loaded = self.load_ahead();
        self.reclaim();
        let publisher = self.lock();
        if built_with.is_some_and(|registry| !self.registry.is_current(registry)) {
            drop(publisher);
            return Err(GraphCommandError::TopologyMoved);
        }
        let mut change = self.change_on(&publisher);
        let edited = edit(&mut change)
            .and_then(|()| loaded.check(&change, &[]))
            .and_then(|()| change.attach());
        if let Err(error) = edited {
            // The change's instances drop off the lock.
            drop(publisher);
            drop(change);
            return Err(error);
        }
        let discarded = change.take_discarded();
        let result = self.commit_locked(publisher, change.compile(), None::<fn(&mut _)>);
        // Modules the edit displaced drop off the lock too.
        drop(discarded);
        result
    }

    /// Publishes `prepared` and commits the mirrors under `publisher`. A
    /// stale change is refused before the empty-change shortcut, so a caller
    /// never commits work planned against a topology that has moved.
    /// Whatever the change or the publication leaves to free is dropped
    /// after the guard is released.
    ///
    /// A change with `retain` records a document of its own: even empty, it
    /// cancels a timed edit waiting, whose document would replace it as it
    /// is adopted (`TopologyMoved`, nothing changed, when that edit landed
    /// meanwhile). An empty change without, such as removing a module that
    /// is not there, changes nothing and cancels nothing.
    fn commit_locked(
        &self,
        mut publisher: MutexGuard<'_, Publisher>,
        mut prepared: PreparedChange,
        retain: Option<impl FnOnce(&mut RuntimeState)>,
    ) -> Result<Committed, GraphCommandError> {
        if prepared.base_generation != publisher.generation() {
            drop(publisher);
            drop(prepared);
            return Err(GraphCommandError::TopologyMoved);
        }
        // The authored writes recorded since the change was planned (taken
        // just now, as the publisher was locked, or before), which its
        // document lacks: recorded again on top of it.
        let Some(since) = authored::Since::of(&prepared, &self.state) else {
            drop(publisher);
            drop(prepared);
            return Err(GraphCommandError::TopologyMoved);
        };
        let writes = std::mem::take(&mut prepared.writes);
        // Every commit counts, even one that publishes nothing (a reload or
        // an edit batch that only writes controls): conservative. Under the
        // publisher, as a write records itself (publisher, then the log).
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .edited();
        if prepared.is_empty() {
            let Some(retain) = retain else {
                drop(publisher);
                return Ok(Committed::default());
            };
            if !publisher.cancel_timed(|| CancelCause::Commit) {
                drop(publisher);
                drop(prepared);
                return Err(GraphCommandError::TopologyMoved);
            }
            let fence = authored::Fence::open(&self.pending, &self.state, (&VecDeque::new(), None));
            retain(&mut self.state.lock().unwrap());
            since.rebase(&self.state, (&[], &writes));
            fence.close(
                (&self.pending, &self.state),
                (&[], &writes),
                (&mut VecDeque::new(), None),
            );
            let contested = self.contested(&[], &writes);
            drop(publisher);
            #[cfg(test)]
            tests::after_commit();
            return Ok(Committed {
                contested,
                ..Committed::default()
            });
        }
        // Once the audio side is gone, `publish` refuses with
        // `AudioThreadStopped` rather than a `QueueFull` to retry forever.
        if !self.reclaimer.threaded() && publisher.audio_alive() && self.backlogged(&publisher) {
            drop(publisher);
            drop(prepared);
            return Err(GraphCommandError::QueueFull);
        }
        // Under the publisher, where a schedule write records itself, so
        // each survivor re-resolves the schedule it will be playing.
        let written = match rebind::pack(&mut prepared) {
            Ok(packed) => packed.written,
            Err(error) => {
                drop(publisher);
                drop(prepared);
                return Err(error);
            }
        };
        let published = match publisher.publish(prepared) {
            Ok(published) => published,
            Err(Refused { error, change }) => {
                drop(publisher);
                drop(change);
                return Err(error);
            }
        };
        for schedule in written {
            schedule.record();
        }
        let retain = |state: &mut RuntimeState| {
            if let Some(retain) = retain {
                retain(state);
            }
        };
        // Authored writes not yet recorded that the change replaced are
        // forgotten (see `authored::Fence`).
        let fence = authored::Fence::open(&self.pending, &self.state, (&VecDeque::new(), None));
        let mut committed = self.commit_published(&publisher, published, &self.port(), retain);
        let discarded = committed.discarded();
        since.rebase(&self.state, (&discarded, &writes));
        fence.close(
            (&self.pending, &self.state),
            (&discarded, &writes),
            (&mut VecDeque::new(), None),
        );
        committed.contested = self.contested(&discarded, &writes);
        drop(publisher);
        #[cfg(test)]
        tests::after_commit();
        self.settle();
        Ok(committed)
    }

    /// Commits the runtime mirrors to `published`, now the publisher's
    /// mirror, under `publisher`, built modules' surfaces submitting
    /// through `port`, then runs `retain` on the state.
    fn commit_published(
        &self,
        publisher: &Publisher,
        published: publisher::Published,
        port: &RequestPort,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Committed {
        let mirrors = (&*self.control_surfaces, &*self.module_ports, &*self.state);
        Self::commit_mirrors(mirrors, publisher, published, port, retain)
    }

    /// [`Self::commit_published`], on the mirrors given.
    fn commit_mirrors(
        (control_surfaces, module_ports, state): Mirrors<'_>,
        publisher: &Publisher,
        published: publisher::Published,
        port: &RequestPort,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Committed {
        let mirror = publisher.mirror();
        let removed: Vec<&String> = published
            .previous
            .modules
            .keys()
            .filter(|id| !mirror.modules.contains_key(*id))
            .collect();

        {
            // Retired under the publisher, so a write racing this commit
            // never reaches the module that replaces one (see
            // `invention::declared`).
            let mut surfaces = control_surfaces.lock().unwrap();
            for id in &removed {
                if let Some(surface) = surfaces.shift_remove(*id) {
                    surface.retire();
                }
            }
            for id in published.built.keys() {
                if let Some(surface) = surfaces.get(id) {
                    surface.retire();
                }
            }
            // Published now, so each built module's writes are requests
            // resolved against this generation, where it is the module.
            for (id, module) in &published.built {
                match &module.surface {
                    Some(surface) => {
                        surface.activate(port.to(id));
                        surfaces.insert(id.clone(), surface.clone());
                    }
                    None => {
                        surfaces.shift_remove(id);
                    }
                }
            }
        }
        *module_ports.lock().unwrap() = mirror
            .modules
            .iter()
            .map(|(id, module)| (id.clone(), module.ports.clone()))
            .collect();
        {
            let mut state = state.lock().unwrap();
            for id in &removed {
                state.modules.shift_remove(*id);
                state.sample_loads.removed(id);
                state.written_since.forget(id);
                state.performed.forget(id);
                state.document_remove_module(id);
            }
            for (id, module) in &published.built {
                let carried = module.carried || module.kept;
                state
                    .sample_loads
                    .built(id, module.sample_loads.as_ref(), carried);
                // A carried instance plays on with what was written to it.
                if module.carried {
                    state.carry_module(id, &module.info, false);
                    continue;
                }
                state.modules.insert(id.clone(), module.info.clone());
                state.written_since.forget(id);
                state.performed.forget(id);
                state.document_upsert_module(id, &module.info, module.surface.as_ref());
            }
            state.connections = mirror.edges.iter().map(connection_info).collect();
            retain(&mut state);
        }

        let mut committed = Committed {
            stopped: removed.into_iter().cloned().collect(),
            ..Committed::default()
        };
        for (id, module) in published.built {
            if published.previous.modules.contains_key(&id) {
                committed.stopped.push(id.clone());
            }
            if module.carried {
                committed.carried.push(id.clone());
            }
            for (name, handle) in module.handles {
                committed.handles.insert(format!("{id}.{name}"), handle);
            }
            committed.started.push(module.info);
        }
        committed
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

    /// Adds a module, replacing one with the same id in place. Built
    /// against the live graph's current registry (see [`Self::build_then`]).
    pub(crate) fn add_module(
        &self,
        sample_rate: u32,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<Committed, GraphCommandError> {
        let swap = (id, module_type, config, false);
        self.build_then(sample_rate, swap, |_| Ok(()))
    }

    /// Replaces an existing module. Compatible connections survive when
    /// `preserve_connections` is true; otherwise all of its connections go.
    /// A count-only change of a development instance playing voices takes
    /// over the running instance (see [`count_only_swap`]).
    pub(crate) fn swap_module(
        &self,
        sample_rate: u32,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
        preserve_connections: bool,
    ) -> Result<Committed, GraphCommandError> {
        let swap = (id, module_type, config, true);
        self.build_then(sample_rate, swap, |change| {
            if !change.contains(id) {
                return Err(GraphCommandError::UnknownModule(id.to_string()));
            }
            if !preserve_connections {
                change.disconnect_module(id);
            }
            Ok(())
        })
    }

    /// Builds module `id` against the current registry, off the publisher's
    /// lock, then under the lock runs `edit` and upserts the module. When a
    /// commit adopts another registry in between (a reload that changed a
    /// development's definition, say), the module is dropped and built again
    /// against the new one, up to [`BUILD_ATTEMPTS`] times in all, after
    /// which the edit fails with [`GraphCommandError::TopologyMoved`].
    /// With `carry`, a count-only change of the running module takes it
    /// over (see [`count_only_swap`]).
    fn build_then(
        &self,
        sample_rate: u32,
        (id, module_type, config, carry): (&str, &str, &serde_json::Value, bool),
        edit: impl Fn(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        let mut attempt = 1;
        loop {
            let registry = self.registry.current();
            let policy = self.graph_policy();
            let build = || GraphChange::build(&registry, sample_rate, id, module_type, config);
            let mut built = match policy.run(build) {
                Ok(built) => Some(built),
                // A registry adopted since may know the type, or build it.
                Err(_) if attempt < BUILD_ATTEMPTS && !self.registry.is_current(&registry) => {
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            // `built` is held out here so a refused edit drops the module
            // after `edit_against` releases the publisher, not inside the
            // closure.
            let result = self.edit_against(Some(&registry), |change| {
                // Under the publisher: a reload that committed another
                // policy since the build moves the topology too.
                if self.policy_moved(&policy) {
                    return Err(GraphCommandError::TopologyMoved);
                }
                edit(change)?;
                let built = built.take().expect("upserted once");
                match carry && self.count_only_swap(&registry, id, &built) {
                    true => change.upsert_carried(id, built),
                    false => change.upsert(id, built),
                }
                Ok(())
            });
            drop(built);
            match result {
                // Under the publisher, only a registry or a policy adopted
                // since the build moves the topology.
                Err(GraphCommandError::TopologyMoved) if attempt < BUILD_ATTEMPTS => attempt += 1,
                result => return result,
            }
        }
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

/// An edge in the runtime's connection form.
fn connection_info(edge: &RoutingConnection) -> RuntimeConnectionInfo {
    RuntimeConnectionInfo {
        from: edge.from_module.clone(),
        from_port: edge.from_port.clone(),
        to: edge.to_module.clone(),
        to_port: edge.to_port.clone(),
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

/// What a change loaded ahead of itself (see [`LiveGraph::load_ahead`]).
pub(crate) struct LoadedAhead(crate::invention::sample_loading::Unloaded);

impl LoadedAhead {
    /// Loads ahead for a change to the runtime holding `state`.
    pub(crate) fn of(state: &Mutex<RuntimeState>) -> Self {
        Self(crate::invention::sample_loading::before_change(state))
    }

    /// Refuses `change` unless it removes or rebuilds each module whose
    /// recordings did not load, or `writes` (module, key) rewrite its
    /// recordings or its `loading`.
    pub(crate) fn check(
        self,
        change: &GraphChange,
        writes: &[(&str, &str)],
    ) -> Result<(), GraphCommandError> {
        let rewrites = |id: &str| {
            (writes.iter()).any(|(module, key)| {
                *module == id && (*key == "loading" || key.starts_with("asset."))
            })
        };
        (self.0)
            .check(|id| change.replaces(id) || rewrites(id))
            .map_err(GraphCommandError::ModuleBuildFailed)
    }
}
