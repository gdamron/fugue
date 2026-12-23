//! Invention runtime for executing modular synthesis inventions.

use crate::agents::AgentManager;
use crate::modules::{AudioBackend, AudioDriver, NullBackend};
use crate::registry::ModuleRegistry;
use crate::scripting::ScriptManager;
use crate::{ControlSurface, GraphModule};
use indexmap::IndexMap;
use std::sync::{Arc, Mutex};

use super::graph::{RoutingConnection, SignalGraph};
use super::orchestration::{ModulePorts, RuntimeController, RuntimeSnapshot};
use super::publish::LiveGraph;
use super::render_health::live::{LiveHealth, LiveRender};
use super::state::{RuntimeState, RuntimeStatus};

/// Type alias for module instances stored in the runtime.
pub type ModuleInstance = GraphModule;
/// A module's controls, shared by everything that reads or writes them.
pub type ControlSurfaceInstance = Arc<dyn ControlSurface + Send + Sync>;

pub(crate) mod acks;
mod clock;
pub(crate) mod control_timing;
pub(crate) mod controls;
mod describe;
mod editing;
mod error;
mod health;
mod notes;
mod orchestration;
mod pause;
mod pending;
mod ports;
mod taps;
pub(crate) mod timed;

pub use acks::ControlAcks;
pub use error::GraphCommandError;
pub(crate) use pause::request_pause;
pub(crate) use ports::{module_ports, validate_input_port, validate_output_port};

/// A prepared invention ready to run.
pub struct InventionRuntime {
    /// All modules in the invention.
    pub(crate) modules: IndexMap<String, ModuleInstance>,
    /// Sink modules that drive processing.
    pub(crate) sinks: Vec<String>,
    /// Shared runtime control surfaces keyed by module id. Already shared at
    /// build time so control schedulers can hold a weak reference to the same
    /// directory the runtime serves.
    pub(crate) control_surfaces: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    /// Signal routing connections.
    pub(crate) routing: Vec<RoutingConnection>,
    /// Module registry for building new modules at runtime.
    pub(crate) registry: ModuleRegistry,
    /// The registry as it was before development factories were registered,
    /// kept so a reload can re-validate a new document from a clean slate.
    pub(crate) base_registry: ModuleRegistry,
    /// Sample rate for building new modules at runtime.
    pub(crate) sample_rate: u32,
    /// Shared runtime snapshot for orchestration and introspection.
    pub(crate) state: Arc<Mutex<RuntimeState>>,
}

impl InventionRuntime {
    /// What building it set aside without refusing it, each naming the
    /// module it is in; empty when it set nothing aside.
    pub fn load_warnings(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state
            .load_warnings
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// Starts audio playback using the default AudioDriver.
    pub fn start(self) -> Result<RunningInvention, Box<dyn std::error::Error>> {
        let audio = AudioDriver::new()?;
        self.start_with_backend(audio)
    }

    /// Starts audio playback with a custom audio backend.
    ///
    /// This allows using alternative audio backends such as file writers,
    /// network streamers, or null outputs for testing.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// // Use a custom audio backend
    /// let backend = MyCustomBackend::new();
    /// let running = runtime.start_with_backend(backend)?;
    /// ```
    pub fn start_with_backend<B: AudioBackend + 'static>(
        self,
        backend: B,
    ) -> Result<RunningInvention, Box<dyn std::error::Error>> {
        self.start_running(backend, true)
    }

    /// Starts the invention with `backend` as [`Self::start_with_backend`]
    /// does, but starts no script host and no agent worker: no `code`
    /// module's script is run and no `agent` module contacts its backend,
    /// neither now nor for a module a later edit adds. Their modules are
    /// built and keep their controls, so a host that must never run a
    /// document's scripts or agents (a server reading a piece's controls,
    /// say) can still read everything else a started piece reports.
    /// On wasm32 the host page, not this runtime, runs `code` modules, so
    /// there this keeps nothing from running.
    pub fn start_without_hosts<B: AudioBackend + 'static>(
        self,
        backend: B,
    ) -> Result<RunningInvention, Box<dyn std::error::Error>> {
        self.start_running(backend, false)
    }

    /// Starts audio with `backend`, and the scripts and agents when `hosts`.
    fn start_running<B: AudioBackend + 'static>(
        self,
        mut backend: B,
        hosts: bool,
    ) -> Result<RunningInvention, Box<dyn std::error::Error>> {
        let module_ports = Arc::new(Mutex::new(module_ports(&self.modules)));

        // Master observers shared with the graph: the audio thread feeds them,
        // and the daemon samples the clone held on `RunningInvention`.
        let master = super::graph::MasterObservers::live();

        let mut graph = SignalGraph::new(self.modules, self.sinks, self.routing, master.clone());
        graph.set_sample_rate(backend.sample_rate());
        graph.diagnostics = backend.diagnostics();
        // Compile the first topology here, so the audio thread's first block
        // does not allocate.
        graph.recompile();

        let control_surfaces = self.control_surfaces;
        // A backend that never renders has every change settled as it is
        // submitted (see `NullBackend`).
        let settle = (&backend as &dyn std::any::Any)
            .downcast_ref::<NullBackend>()
            .map(NullBackend::settle_handle);
        // From here on the publisher is the only way the graph changes.
        let live = LiveGraph::link(
            &mut graph,
            self.state.clone(),
            control_surfaces.clone(),
            module_ports.clone(),
            Arc::new(self.registry),
            settle,
        );
        // Removed modules (a sink finalizing its file, say) are freed on a
        // control thread within a few blocks, not at the next edit, and the
        // note offs the request channel holds for want of room are queued.
        reclaimer_started(live.start_reclaimer())?;

        // Pause and resume reach the audio thread through the transport.
        let transport = graph.transport.clone();

        // A device that reports its callbacks' timing waits on the render,
        // which then measures itself (see `render_health`).
        let health = Arc::new(LiveHealth::new(backend.diagnostics()));
        let paced = backend.diagnostics().is_some();
        let mut render_health = LiveRender::new(health.clone(), backend.sample_rate(), paced);

        // Requests timed by wall clock are placed on the transport through
        // an anchor at each device callback. wasm32 has no `Instant` clock.
        let mut clock = (!cfg!(target_arch = "wasm32")).then(|| {
            clock::CallbackClock::start(
                &graph.transport,
                backend.sample_rate(),
                backend.diagnostics(),
            )
        });

        // The audio callback owns the graph, so processing does not lock it.
        // Each callback fills its buffer in `block_size`-frame blocks.
        backend.start(Box::new(move |left: &mut [f32], right: &mut [f32]| {
            if let Some(clock) = &mut clock {
                clock.anchor(&graph.transport, graph.current_sample);
            }
            let frames = left.len().min(right.len());
            if frames == 0 {
                // A backend with no clock settling a change (see
                // `NullBackend`); a device stream never asks for this.
                graph.process_block(left, right);
                render_health.publish(&graph);
                return;
            }
            render_health.render(&mut graph, frames, |graph| {
                let block = graph.block_size.clamp(1, crate::MAX_BLOCK);
                let mut done = 0;
                while done < frames {
                    let n = (frames - done).min(block);
                    graph.process_block(&mut left[done..done + n], &mut right[done..done + n]);
                    done += n;
                }
            });
        }))?;
        // From the next callback, the hook the backend asks for (a test
        // device's, or the driver's environment).
        health.set_forced_slow(backend.forced_slow());

        {
            self.state.lock().unwrap().running = true;
        }

        let running = RunningInvention {
            backend: Box::new(backend),
            control_surfaces,
            live,
            base_registry: self.base_registry,
            sample_rate: self.sample_rate,
            state: self.state,
            module_ports,
            scripts: ScriptManager::default(),
            agents: AgentManager::default(),
            event_sink: Arc::new(Mutex::new(None)),
            master,
            transport,
            hosts,
            health,
        };
        if hosts {
            running.scripts.start_all(running.controller());
            running.agents.start_all(running.controller());
        }
        Ok(running)
    }
}

/// Turns the reclaimer thread's start into the runtime's: a host with
/// threads that cannot start one does not start, because held note offs
/// would then wait for a later write. wasm32 has no threads, and reclaims on
/// the thread that changes or writes instead.
fn reclaimer_started(started: std::io::Result<()>) -> Result<(), Box<dyn std::error::Error>> {
    match started {
        Err(_) if cfg!(target_arch = "wasm32") => Ok(()),
        Err(error) => Err(format!("could not start the reclaimer thread: {error}").into()),
        Ok(()) => Ok(()),
    }
}

/// Returns whether a one-shot playthrough has ended, observed through module
/// controls rather than the audio graph (safe from any thread while audio
/// runs). `source` names the authoritative module; `None` watches every
/// module exposing an `ended` control (any true wins). Errors when the named
/// module is missing or lacks the control, or when nothing exposes it.
pub(crate) fn end_reached_in(
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
    source: Option<&str>,
) -> Result<bool, String> {
    let mut candidates = 0usize;
    let mut ended = false;
    for (id, surface) in surfaces.iter() {
        if let Some(wanted) = source {
            if id != wanted {
                continue;
            }
        }
        match surface.get_control("ended") {
            Ok(crate::ControlValue::Bool(value)) => {
                candidates += 1;
                ended = ended || value;
            }
            Ok(_) => return Err(format!("module '{}' has a non-boolean 'ended' control", id)),
            Err(_) => {
                if source.is_some() {
                    return Err(format!("module '{}' has no 'ended' control", id));
                }
            }
        }
    }
    if candidates == 0 {
        return Err(match source {
            Some(wanted) => format!("unknown end source module '{}'", wanted),
            None => "no module exposes an 'ended' control; playback would never stop \
                     (use a one_shot sequencer or stop manually)"
                .to_string(),
        });
    }
    Ok(ended)
}

/// A running invention with audio output.
pub struct RunningInvention {
    backend: Box<dyn AudioBackend>,
    pub(crate) control_surfaces: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    /// The single path by which the audio graph changes. Also holds the
    /// registry live edits build against (see [`Self::registry`]).
    pub(crate) live: LiveGraph,
    pub(crate) base_registry: ModuleRegistry,
    pub(crate) sample_rate: u32,
    pub(crate) state: Arc<Mutex<RuntimeState>>,
    pub(crate) module_ports: Arc<Mutex<IndexMap<String, ModulePorts>>>,
    scripts: ScriptManager,
    agents: AgentManager,
    /// Shared, late-bindable sink for runtime events. Empty until a host calls
    /// [`Self::set_event_sink`]; shared by `Arc` with every snapshot (and thus
    /// with scripts/agents started at build time) so an install is observed
    /// even by writers created before it.
    event_sink: super::orchestration::EventSinkSlot,
    /// Master-output observers shared with the audio-thread graph: the level
    /// meter the daemon drains to emit `MeterLevel`, and the spectrum tap its
    /// analyser reads.
    master: super::graph::MasterObservers,
    /// The graph's transport, which pause and resume are requested on (see
    /// [`Self::pause`]).
    transport: Arc<crate::control_request::Transport>,
    /// Whether scripts and agents run: false when started with
    /// [`InventionRuntime::start_without_hosts`].
    hosts: bool,
    /// What the render function publishes about keeping up, and the
    /// forced-slow hook (see [`Self::set_forced_slow`]).
    health: Arc<LiveHealth>,
}

impl RunningInvention {
    /// Returns whether a one-shot playthrough has ended (see
    /// `end_reached_in`): observed via module controls, so it is safe to
    /// poll from a control thread while audio runs.
    pub fn end_reached(&self, source: Option<&str>) -> Result<bool, String> {
        let surfaces = self.control_surfaces.lock().unwrap();
        end_reached_in(&surfaces, source)
    }

    /// Stops audio playback.
    pub fn stop(mut self) {
        self.scripts.stop_all();
        self.agents.stop_all();
        {
            let mut state = self.state.lock().unwrap();
            state.running = false;
            state.paused = false;
        }
        self.backend.stop();
        // Nothing waiting applies now: each timed write is announced refused.
        self.live.abandon_writes();
        self.announce_applied();
    }

    /// Returns a handle that reads and writes the playing graph's controls
    /// and state, for another thread to keep.
    pub fn snapshot(&self) -> RuntimeSnapshot {
        RuntimeSnapshot {
            state: self.state.clone(),
            control_surfaces: self.control_surfaces.clone(),
            event_sink: self.event_sink.clone(),
            live: Some(self.live.clone()),
            offline: None,
        }
    }

    /// Installs the sink that recorded control writes announce themselves to.
    ///
    /// Idempotent and safe to call after `start()`: the slot is shared with
    /// every snapshot (including those already captured by conducting scripts
    /// and agents), so writes from writers created before this call are routed
    /// to `sink` too.
    pub fn set_event_sink(&self, sink: Arc<dyn crate::RpcEventSink>) {
        *self.event_sink.lock().unwrap() = Some(sink);
    }

    /// Returns the mixed master output's peak and RMS levels since the
    /// previous call, and where that window ended on the audio clock; the
    /// next window starts here. Intended for one fixed-cadence sampler that
    /// turns each reading into a `MeterLevel` event.
    ///
    /// Each call takes the window it returns, so two samplers would split
    /// the output between them rather than each seeing all of it. Calls are
    /// serialized, and every rendered block lands in exactly one window.
    /// Never blocks the audio thread.
    pub fn master_meter(&self) -> super::MasterLevels {
        // The audio clock counts the frames the backend renders, at its rate,
        // which need not be the rate the invention was built at.
        self.master.levels.drain(self.backend.sample_rate())
    }

    /// Starts reading the master output for spectrum analysis, from now on.
    ///
    /// The audio thread collects only while a reader is alive, so an
    /// invention nobody is watching pays one relaxed load per block. Any
    /// number of readers may exist; each sees every sample written after it
    /// started.
    #[cfg(feature = "spectrogram")]
    pub fn spectrum_reader(&self) -> crate::spectrum::SpectrumReader {
        self.spectrum_tap().reader()
    }

    /// Whether the audio thread is collecting for any spectrum reader.
    #[cfg(feature = "spectrogram")]
    pub fn spectrum_collecting(&self) -> bool {
        self.spectrum_tap().is_collecting()
    }

    #[cfg(feature = "spectrogram")]
    fn spectrum_tap(&self) -> &crate::spectrum::SpectrumTap {
        self.master
            .spectrum
            .as_ref()
            .expect("a live runtime always taps its master output")
    }

    /// Returns a serializable copy of the graph as it is now: its modules
    /// with their ports, control values and timelines, its connections and
    /// its status.
    pub fn full_snapshot(&self) -> crate::RuntimeFullSnapshot {
        let mut timelines = self.live.timelines();
        let module_ports = self.module_ports.lock().unwrap();
        let mut snapshot = self.snapshot().full_snapshot_with_ports(&module_ports);
        for module in &mut snapshot.modules {
            module.timeline = timelines.remove(&module.info.id);
        }
        snapshot.status = self.with_audio_diagnostics(snapshot.status);
        snapshot
    }

    /// The registry modules are built and described against now: the one
    /// the latest reload adopted, shared with every controller through the
    /// live graph.
    pub(crate) fn registry(&self) -> Arc<ModuleRegistry> {
        self.live.registry()
    }

    /// Returns a handle that edits the playing graph.
    pub fn controller(&self) -> RuntimeController {
        RuntimeController {
            snapshot: self.snapshot(),
            // A live controller builds through `live`, against the live
            // graph's current registry, so one that outlives a reload builds
            // what the reload adopted.
            registry: None,
            sample_rate: self.sample_rate,
            graph: None,
            live: Some(self.live.clone()),
            module_ports: self.module_ports.clone(),
        }
    }

    fn with_audio_diagnostics(&self, mut status: RuntimeStatus) -> RuntimeStatus {
        status.diagnostics = (self.backend.diagnostics()).map(|diagnostics| {
            let mut snapshot = diagnostics.snapshot();
            snapshot.table_ramp_jumps = self.table_ramp_jumps();
            snapshot
        });
        status
    }

    /// How many scheduled ramps jumped to their values for want of room in
    /// the request drain since playback started (see
    /// [`crate::AudioDiagnosticsSnapshot::table_ramp_jumps`]).
    pub fn table_ramp_jumps(&self) -> u64 {
        self.live.table_ramp_jumps()
    }

    /// Returns the declarative document describing the current graph: the
    /// authored document as loaded, updated by runtime mutations, with
    /// connections mirrored from the live topology. `None` when the graph
    /// was assembled without a document.
    pub fn document(&self) -> Option<crate::Invention> {
        self.live.adopt_landed();
        self.state.lock().unwrap().document()
    }

    /// [`Self::document`] once every authored write made so far has applied
    /// (or been refused), waiting a bounded time for the audio thread to
    /// take them: what a save or an export writes. An authored write is
    /// recorded as it applies, a block or so after it is made, so a write
    /// a caller was already told about is never left out. One the audio
    /// thread has still not taken after the wait (a stalled stream) is left
    /// out, and recorded once it applies.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn document_to_save(&self) -> Option<crate::Invention> {
        self.document_to_save_with_epoch().0
    }

    /// How many authored writes the retained document has recorded so
    /// far. An authored write is recorded as it applies, so one still
    /// pending when its reply was sent is recorded later: a host that sees
    /// this move between its own commands knows the document changed.
    pub fn authored_epoch(&self) -> u64 {
        self.live.authored_epoch()
    }

    /// [`Self::document`] and the [`Self::authored_epoch`] it holds every
    /// recorded write up to, read together. A host that pairs a document
    /// with its own revision of it reads them so: read apart, a write
    /// recorded in between would be counted without being held.
    pub fn document_with_epoch(&self) -> (Option<crate::Invention>, u64) {
        self.live.document_with_epoch()
    }

    /// [`Self::document_to_save`] and its epoch, read together (see
    /// [`Self::document_with_epoch`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn document_to_save_with_epoch(&self) -> (Option<crate::Invention>, u64) {
        self.live
            .settle_authored(crate::invention::publish::APPLY_WAIT);
        self.document_with_epoch()
    }

    /// Exports the session's log of applied control requests, each with
    /// the sample it applied at, for an offline render of the invention as
    /// loaded to replay (see [`crate::invention::request_log`]).
    pub fn request_log(&self) -> crate::RequestLog {
        let state = self.state.lock().unwrap();
        let actors = state
            .modules
            .values()
            .filter(|module| matches!(module.module_type.as_str(), "code" | "agent"));
        let actors = actors.count() as u64;
        drop(state);
        crate::RequestLog {
            sample_rate: self.sample_rate,
            actors,
            ..self.live.request_log()
        }
    }
}

#[cfg(test)]
mod tests;
