//! Structural edits timed like control requests: a prepared change
//! (an ApplyEdits batch, a reload, a swap) that lands on the sample its
//! time resolves to, rather than at the next block.
//!
//! The change is prepared and validated now, against the graph that is
//! playing, and queued as a request (see `graph::publication::landing`).
//! It applies only to that graph: any other change published before it
//! lands cancels it, and it is refused (`TargetGone`). Its document change
//! is recorded when it lands, as the publisher adopts it: at the next call
//! that takes the publisher.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use indexmap::IndexMap;

use super::change::BuiltModule;
use super::publisher::Retain;
use super::timed_chain::Chained;
use super::timed_status::{CancelCause, EditStatus};
use super::watch::{condition_of, Part};
use super::{authored, rebind};
use super::{
    publisher, Committed, DocumentStep, LiveGraph, Mirrors, PendingLog, PreparedChange, Publisher,
    Refused, TopologyMirror,
};
use crate::control_request::{BeatSpec, BeatTime, Outcome, Refusal, RequestId, When};
use crate::invention::audio_assets;
use crate::invention::orchestration::ModulePorts;
use crate::invention::request_log::{LoggedBeat, LoggedEdit, LoggedWhen};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::runtime::GraphCommandError;
use crate::invention::state::RuntimeState;
use crate::ControlValue;
use crate::ModuleRegistry;

/// When a timed edit lands, resolved against the graph that is playing.
#[derive(Clone, Copy, Debug)]
pub(crate) enum EditTime<'a> {
    /// On this sample of the transport.
    AtSample(u64),
    /// This many samples from now.
    AfterSamples(u64),
    /// On clock `clock`'s beat `spec` (one beat, not a repeating grid):
    /// the sample the clock reaches it on.
    Beat { clock: &'a str, spec: BeatSpec },
    /// [`Self::Beat`] on the clock module `module` counts on (see
    /// `crate::invention::timelines`).
    BeatOf { module: &'a str, spec: BeatSpec },
    /// [`Self::Beat`] on the invention's first clock.
    FirstClock(BeatSpec),
    /// Once every one of `parts` has happened: on the sample when that is
    /// a segment start (another request applying, a control crossing),
    /// otherwise at the next segment start, reported late. Not on the wire
    /// yet: no front door names a condition.
    #[cfg_attr(not(test), allow(dead_code))]
    Condition(&'a [Part<'a>]),
}

/// Module types whose scripts or agents a commit starts and stops, which
/// a timed edit cannot do yet as it lands.
const FOLLOWED_UP: [&str; 2] = ["code", "agent"];

/// When a timed edit lands, as a request is timed and as its status says.
pub(super) struct Landing {
    pub(super) when: When,
    /// The sample it is timed on, when it names one.
    pub(super) sample: Option<u64>,
    /// Its beat, when it is timed in beats.
    pub(super) beat: Option<LoggedBeat>,
}

impl Landing {
    fn at(when: When) -> Self {
        let sample = match when {
            When::AtSample(sample) => Some(sample),
            _ => None,
        };
        Self {
            when,
            sample,
            beat: None,
        }
    }
}

/// What queueing a timed edit needs, resolved against the graph playing.
struct ResolvedEdit {
    /// The authored writes recorded since it was planned, which its
    /// document lacks: folded in once it is queued.
    since: authored::Since,
    landing: Landing,
    chain: Vec<Chained>,
    /// What the request log records of it.
    logged: Option<LoggedEdit>,
}

impl LiveGraph {
    /// Takes the publisher, first catching up with the audio thread: taking
    /// its timed edits' outcomes into the ledger (forgetting one it
    /// refused), then recording the authored writes it applied and adopting
    /// a timed edit it landed, in order (see `publish::authored`), so
    /// whatever is resolved under it sees the graph playing.
    pub(super) fn lock(&self) -> MutexGuard<'_, Publisher> {
        let mut publisher = self.publisher.lock().unwrap();
        self.catch_up(&mut publisher);
        publisher
    }

    /// Adopts a timed edit the audio thread has landed, if any, and records
    /// every authored write applied, in the order they took effect, so what
    /// is read next describes what is playing (see `publish::authored`).
    pub(crate) fn adopt_landed(&self) {
        drop(self.lock());
    }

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

    /// Where timed edit `id` stands, if the ledger still remembers it.
    pub(crate) fn timed_status(&self, id: RequestId) -> Option<EditStatus> {
        self.lock().ledger().status(id)
    }

    /// Every timed edit whose status changed since the last call, in the
    /// order they changed.
    pub(crate) fn take_timed_changes(&self) -> Vec<EditStatus> {
        self.lock().ledger().take_changes()
    }

    /// What adopting timed edit `id` committed (its built modules'
    /// handles), once it is adopted; taken once.
    pub(crate) fn take_timed_committed(&self, id: RequestId) -> Option<Committed> {
        self.lock().ledger().take_committed(id)
    }

    /// Cancels the timed edit waiting, if any, as the invention stops, or
    /// adopts it when it has landed (see `RunningInvention::settle_requests`).
    pub(crate) fn settle_timed(&self) {
        let mut publisher = self.lock();
        if !publisher.cancel_timed(|| CancelCause::Stopping) {
            self.catch_up(&mut publisher);
        }
    }

    /// [`Self::commit_built_when`] for a change that writes nothing,
    /// whichever registry its modules were built against.
    #[cfg(test)]
    pub(crate) fn commit_when(
        &self,
        prepared: PreparedChange,
        time: EditTime<'_>,
        ttl: Option<u64>,
        retain: impl FnOnce(&mut RuntimeState) + Send + 'static,
    ) -> Result<RequestId, GraphCommandError> {
        self.commit_built_when(prepared, None, time, ttl, retain, &[])
    }

    /// Queues `prepared` to land at `time`, refused once `ttl` samples have
    /// passed, and `retain` to run on the runtime state as it lands (a
    /// reload's document, say). `writes` (module, control, value) to modules
    /// it keeps play from the sample it lands on (see `timed_chain`).
    /// Returns the request's id, which [`Self::timed_status`] reports on.
    ///
    /// Refused with nothing queued when `prepared` is stale or edits
    /// nothing, another timed edit waits, `time` names an unknown module or
    /// a part that can never be met, or the change adds or removes a module
    /// that runs a script or an agent (`ControlError`). Refused
    /// `TopologyMoved` too when a commit has adopted another registry than
    /// `built_with`, which its modules were built against, so no edit queues
    /// an instance of a superseded definition.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_built_when(
        &self,
        mut prepared: PreparedChange,
        built_with: Option<&Arc<ModuleRegistry>>,
        time: EditTime<'_>,
        ttl: Option<u64>,
        retain: impl FnOnce(&mut RuntimeState) + Send + 'static,
        writes: &[(String, String, ControlValue)],
    ) -> Result<RequestId, GraphCommandError> {
        self.reclaim();
        let mut publisher = self.lock();
        let queued = match self.resolve_timed(&publisher, &mut prepared, built_with, time, writes) {
            Ok(resolved) => {
                self.submit_timed(&mut publisher, prepared, ttl, Box::new(retain), resolved)
            }
            Err(error) => Err(Refused {
                error,
                change: prepared,
            }),
        };
        drop(publisher);
        // A refused change drops here, off the publisher.
        let (id, unchained) = queued.map_err(|refused| refused.error)?;
        self.settle();
        if unchained {
            return Err(GraphCommandError::QueueFull);
        }
        Ok(id)
    }

    /// Checks `prepared` and resolves what queueing it needs against the
    /// graph playing, queueing nothing.
    fn resolve_timed(
        &self,
        publisher: &Publisher,
        prepared: &mut PreparedChange,
        built_with: Option<&Arc<ModuleRegistry>>,
        time: EditTime<'_>,
        writes: &[(String, String, ControlValue)],
    ) -> Result<ResolvedEdit, GraphCommandError> {
        let superseded = built_with.is_some_and(|registry| !self.registry.is_current(registry));
        if superseded || prepared.base_generation != publisher.generation() {
            return Err(GraphCommandError::TopologyMoved);
        }
        let since =
            authored::Since::of(prepared, &self.state).ok_or(GraphCommandError::TopologyMoved)?;
        let landing = self.resolve_edit_time(publisher, prepared, time)?;
        let chain = self.resolve_chain(publisher, writes)?;
        // Under the publisher, where a schedule write records itself, as a
        // commit packs them: each survivor re-resolves the schedule it will
        // be playing, handed over as the edit lands and recorded only once
        // it is adopted. A write racing it while it waits cancels it (see
        // `Publisher::timed_races`).
        rebind::pack(prepared)?;
        let logged = logged_edit(publisher, prepared, time, landing.beat.as_ref());
        Ok(ResolvedEdit {
            since,
            landing,
            chain,
            logged,
        })
    }

    /// Queues `prepared` under `publisher`, its writes ahead of it, and
    /// notes it in the log and the ledger. Returns its id, and whether it
    /// was cancelled again for want of room for its writes.
    #[allow(clippy::result_large_err)] // as `Publisher::publish_timed`
    fn submit_timed(
        &self,
        publisher: &mut Publisher,
        prepared: PreparedChange,
        ttl: Option<u64>,
        retain: Retain,
        resolved: ResolvedEdit,
    ) -> Result<(RequestId, bool), Refused> {
        let ResolvedEdit {
            since,
            landing,
            chain,
            logged,
        } = resolved;
        let port = self.port();
        // The log is locked before the submission, as a write locks it, and
        // until the edit is registered in it: no outcome is received first.
        let mut pending = PendingLog::lock(&self.pending);
        pending.settle();
        let mut submitted = (Vec::new(), false);
        // The writes are queued ahead of the edit, so the audio thread has
        // them waiting when it lands, however soon.
        let before = |id| {
            submitted = self.submit_chain(&mut pending, id, chain)?;
            Ok(())
        };
        let carried = prepared.carried();
        let id = publisher.publish_timed(prepared, landing.when, ttl, retain, port, before)?;
        pending.timed(id, logged);
        let (chained, short) = submitted;
        publisher.chain_timed(chained);
        since.fold_into(publisher);
        let ledger = publisher.ledger();
        ledger.queued(id, landing.sample, landing.beat);
        ledger.carries(id, carried);
        // Short of its chain only if a submission raced this one outside
        // the publisher, which none does: then the edit is cancelled,
        // refusing the writes queued with it. One that landed already is
        // adopted as it is, and reported as what it is, never as refused.
        let unchained = short && publisher.cancel_timed(|| CancelCause::Unchained);
        Ok((id, unchained))
    }

    /// When `prepared`, timed at `time`, lands.
    fn resolve_edit_time(
        &self,
        publisher: &Publisher,
        prepared: &PreparedChange,
        time: EditTime<'_>,
    ) -> Result<Landing, GraphCommandError> {
        let control = GraphCommandError::ControlError;
        let mirror = publisher.mirror();
        refuse_followed(&self.state.lock().unwrap(), mirror, prepared)?;
        let EditTime::Condition(parts) = time else {
            return edit_when(mirror, time);
        };
        if self.requests.watchers_full(false) {
            let full = "Too many requests wait on a condition; try again once some apply";
            return Err(control(full.into()));
        }
        let surfaces = self.control_surfaces.lock().unwrap();
        let condition = condition_of(mirror, &surfaces, parts)?;
        Ok(Landing::at(When::Condition(condition)))
    }
}

/// Refuses `prepared`, a change to the graph `running` mirrors, when it
/// adds, removes or rebuilds a module that runs a script or an agent
/// (`state` names the running ones' types): a timed edit cannot start or
/// stop one as it lands.
pub(super) fn refuse_followed(
    state: &RuntimeState,
    running: &TopologyMirror,
    prepared: &PreparedChange,
) -> Result<(), GraphCommandError> {
    let followed = |id: &String| {
        let module_type = state.modules.get(id).map(|info| info.module_type.as_str());
        module_type.is_some_and(|t| FOLLOWED_UP.contains(&t))
    };
    let gone = (running.modules.keys()).filter(|id| !prepared.mirror.modules.contains_key(*id));
    let builds = |module: &BuiltModule| FOLLOWED_UP.contains(&module.info.module_type.as_str());
    if gone.chain(prepared.built.keys()).any(followed) || prepared.built.values().any(builds) {
        let message = "A timed edit cannot add or remove a code or agent module yet";
        return Err(GraphCommandError::ControlError(message.into()));
    }
    Ok(())
}

/// Refuses timing a change while another timed edit `waits`, or one that
/// `changes` no structure.
pub(super) fn refuse_untimable(waits: bool, changes: bool) -> Result<(), GraphCommandError> {
    let control = |message: &str| Err(GraphCommandError::ControlError(message.into()));
    if waits {
        return control("A timed edit already waits; try again once it lands");
    }
    if !changes {
        return control("Only a structural edit can be timed");
    }
    Ok(())
}

/// When `time`, any but a condition, lands on the graph `mirror` describes:
/// a beat counts on the clock it names, the clock its module counts on, or
/// the first clock.
pub(super) fn edit_when(
    mirror: &TopologyMirror,
    time: EditTime<'_>,
) -> Result<Landing, GraphCommandError> {
    let beat = |clock: u32, spec: BeatSpec| {
        let id = mirror.modules.get_index(clock as usize).map(|(id, _)| id);
        let when = When::Beat(BeatTime {
            clock,
            spec,
            ramp: None,
        });
        Landing {
            beat: id.map(|id| logged_beat(id, spec)),
            ..Landing::at(when)
        }
    };
    Ok(match time {
        EditTime::AtSample(sample) => Landing::at(When::AtSample(sample)),
        EditTime::AfterSamples(samples) => Landing::at(When::AfterSamples(samples)),
        EditTime::Beat { clock, spec } => beat(mirror.beat_clock(clock, Some(clock))?, spec),
        EditTime::BeatOf { module, spec } => beat(mirror.beat_clock(module, None)?, spec),
        EditTime::FirstClock(spec) => beat(mirror.first_clock()?, spec),
        EditTime::Condition(_) => {
            let message = "This edit cannot be timed on a condition";
            return Err(GraphCommandError::ControlError(message.into()));
        }
    })
}

/// Adopts the timed edit the audio thread landed, if any, under
/// `publisher`: the publisher's side, then the runtime's mirrors and
/// document, as `LiveGraph::commit_with` commits a change. `later` lists
/// the steps still to be recorded after it.
pub(super) fn adopt_into(
    publisher: &mut Publisher,
    (pending, mirrors): (&Mutex<PendingLog>, Mirrors<'_>),
    later: &mut VecDeque<DocumentStep>,
) {
    let Some(publisher::Adopted {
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

/// What the request log records of `prepared`, queued under `publisher`
/// at `time` (`beat`, resolved): none when it cannot replay it.
fn logged_edit(
    publisher: &Publisher,
    prepared: &PreparedChange,
    time: EditTime<'_>,
    beat: Option<&LoggedBeat>,
) -> Option<LoggedEdit> {
    let when = match (time, beat) {
        (EditTime::AtSample(sample), _) => LoggedWhen::AtSample { sample },
        (EditTime::AfterSamples(samples), _) => LoggedWhen::AfterSamples { samples },
        (EditTime::Condition(_), _) => LoggedWhen::Condition,
        (_, Some(beat)) => LoggedWhen::Beat { beat: beat.clone() },
        (_, None) => return None,
    };
    let after = (&prepared.mirror.modules, &prepared.mirror.edges[..]);
    LoggedEdit::queued(when, &publisher.mirror().modules, after, &prepared.built)
}

/// `spec` on clock `clock`, as the request log and the ledger show it.
pub(super) fn logged_beat(clock: &str, spec: BeatSpec) -> LoggedBeat {
    let clock = clock.to_string();
    match spec {
        BeatSpec::After(beats) => LoggedBeat::After { clock, beats },
        BeatSpec::Bar => LoggedBeat::Bar { clock },
        BeatSpec::Grid {
            every,
            offset,
            repeat,
        } => LoggedBeat::Grid {
            clock,
            every,
            offset,
            repeat,
        },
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
