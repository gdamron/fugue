//! Offline invention renderer for host-driven playback.

use indexmap::IndexMap;
use std::sync::{Arc, Mutex};

use crate::agents::AgentManager;
use crate::modules::dac::device_sample;
use crate::scripting::ScriptManager;
use crate::{ControlValue, Invention, InventionBuilder, InventionHandles, ModuleRegistry};

use super::development::rest::RestingScope;
use super::graph::ended::is_end_output;
use super::graph::SignalGraph;
use super::orchestration::controller::{EditedGraph, OfflineGraph};
use super::orchestration::{ModulePorts, OrchestrationRuntime, RuntimeController, RuntimeSnapshot};
use super::runtime::{module_ports, ControlSurfaceInstance, GraphCommandError};
use super::state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState, RuntimeStatus};

#[cfg(target_arch = "wasm32")]
mod audio_file_sink;
mod authored;
mod batch;
mod batch_writes;
mod code_modules;
mod control_writes;
mod editing;
mod health;
mod levels;
mod notes;
mod options;
mod pause;
mod planned;
mod reload;
#[cfg(test)]
mod reload_tests;
mod replay;
mod resting;
mod timed_edits;
mod timed_writes;
mod view_reading;

pub use batch_writes::{AuthoredConfig, RenderEditsReport};
pub use code_modules::CodeModuleRuntimeInfo;
pub use levels::OfflineLevels;
pub use view_reading::ViewReading;

/// Offline renderer for inventions.
///
/// Unlike [`super::runtime::RunningInvention`], this type does not own an audio
/// device. Hosts drive rendering explicitly by providing their own output
/// buffers, which makes the engine suitable for FFI and wasm consumers.
pub struct RenderEngine {
    sample_rate: u32,
    graph: Option<Arc<Mutex<SignalGraph>>>,
    registry: Arc<ModuleRegistry>,
    state: Arc<Mutex<RuntimeState>>,
    control_surfaces: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    module_ports: Arc<Mutex<IndexMap<String, ModulePorts>>>,
    handles: Arc<Mutex<InventionHandles>>,
    /// The invention last loaded, as [`Self::reset`] loads it again.
    last_loaded: Option<Box<Invention>>,
    scripts: ScriptManager,
    agents: AgentManager,
    /// Offline render has no event consumer, so this slot stays empty; it exists
    /// only so snapshots share the [`RuntimeSnapshot`] shape with live runtimes.
    event_sink: super::orchestration::EventSinkSlot,
    /// A live session's requests still to apply (see [`Self::replay`]).
    replay: replay::Replay,
    /// The invention seed loads build under (see [`Self::set_seed`]).
    seed: Option<u64>,
    /// What the device clamp cut since [`Self::take_levels`] last read.
    clamp_counts: levels::ClampCounts,
    /// The notes it plays, once asked to follow them (see
    /// [`Self::follow_notes`]).
    notes: Option<notes::Followed>,
    /// Timed writes settled and not yet taken (see [`Self::take_settled_writes`]).
    settled_writes: timed_writes::SettledWrites,
    /// A replaced invention's timed edit changes not yet taken (see
    /// [`Self::take_request_changes`]).
    edit_changes: timed_edits::EditChanges,
    /// Whether development instances rest as it renders (see
    /// [`Self::set_resting`]).
    resting: bool,
    /// Whether instances retire inaudible tails as it renders, and how far
    /// under its peak a tail falls first (see [`Self::set_retiring`]).
    retiring: resting::Retiring,
    /// Whether a device waits on it, and what it measured (see
    /// [`Self::set_paced`]). Boxed, so an engine stays the size it was.
    health: Box<health::EngineHealth>,
}

impl RenderEngine {
    /// Creates a new renderer with the provided sample rate.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            graph: None,
            registry: Arc::default(),
            state: Arc::new(Mutex::new(RuntimeState {
                sample_rate,
                ..RuntimeState::default()
            })),
            control_surfaces: Arc::new(Mutex::new(IndexMap::new())),
            module_ports: Arc::new(Mutex::new(IndexMap::new())),
            handles: Arc::new(Mutex::new(InventionHandles::empty())),
            last_loaded: None,
            scripts: ScriptManager::default(),
            agents: AgentManager::default(),
            event_sink: Arc::new(Mutex::new(None)),
            replay: replay::Replay::default(),
            seed: None,
            clamp_counts: levels::ClampCounts::default(),
            notes: None,
            settled_writes: Default::default(),
            edit_changes: Default::default(),
            resting: crate::invention::development::rest::DEFAULT_ON,
            retiring: resting::Retiring::default(),
            health: Box::new(health::EngineHealth::new(sample_rate)),
        }
    }

    /// Returns the configured sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Returns a handle that reads and writes the loaded invention's
    /// controls and state. It shares them with the engine until the next
    /// load, then stays on the invention it was taken from.
    pub fn snapshot(&self) -> RuntimeSnapshot {
        RuntimeSnapshot {
            state: self.state.clone(),
            control_surfaces: self.control_surfaces.clone(),
            event_sink: self.event_sink.clone(),
            live: None,
            offline: self.graph.as_ref().map(Arc::downgrade),
        }
    }

    /// Returns a serializable copy of the graph as it is now: its modules
    /// with their ports and control values, its connections and its status.
    pub fn full_snapshot(&self) -> crate::RuntimeFullSnapshot {
        let module_ports = self.module_ports.lock().unwrap();
        self.snapshot().full_snapshot_with_ports(&module_ports)
    }

    /// Returns the declarative document describing the current graph: the
    /// authored document as loaded, updated by runtime mutations, with
    /// connections mirrored from the live topology.
    pub fn document(&self) -> Option<Invention> {
        // With every timed write that applied recorded.
        self.settle_timed_writes();
        self.snapshot().document()
    }

    /// Returns a handle that edits the loaded graph, or `None` when nothing
    /// is loaded. Like [`Self::snapshot`], it stays on the invention it was
    /// taken from: take another after each load.
    pub fn controller(&self) -> Option<RuntimeController> {
        Some(RuntimeController {
            snapshot: self.snapshot(),
            sample_rate: self.sample_rate,
            edited: EditedGraph::Offline(OfflineGraph {
                graph: self.graph.clone()?,
                registry: self.registry.clone(),
                module_ports: self.module_ports.clone(),
            }),
        })
    }

    /// Loads an invention from a parsed value.
    pub fn load_invention(
        &mut self,
        invention: Invention,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut builder = InventionBuilder::new(self.sample_rate);
        if let Some(seed) = self.seed {
            builder = builder.with_seed(seed);
        }
        let (runtime, handles) = builder.build(invention.clone())?;
        *self.handles.lock().unwrap() = handles;
        self.install_runtime(runtime);
        self.last_loaded = Some(Box::new(invention));
        Ok(())
    }

    /// What the last load set aside without refusing it, each naming the
    /// module it is in (a development instance's starting value its control
    /// refuses, say); empty when it set nothing aside. A reload reports what
    /// it sets aside in its own [`ReloadReport::warnings`](crate::ReloadReport::warnings)
    /// and leaves this as the load left it.
    pub fn load_warnings(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state
            .load_warnings
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// Loads an invention from JSON text.
    pub fn load_json(&mut self, json: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.load_invention(Invention::from_json(json)?)
    }

    /// Reloads the most recently loaded invention and clears runtime state.
    pub fn reset(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let invention = self.last_loaded.clone().ok_or("no invention loaded")?;
        self.load_invention(*invention)
    }

    /// Replays a live session's request log (see
    /// [`RunningInvention::request_log`](crate::RunningInvention::request_log)):
    /// from now on, renders apply each logged request at its recorded
    /// sample, splitting the render there as the live block was split, and
    /// lands each timed edit that landed live on its sample, after every
    /// request logged at or before it. Timed edits refused live are left
    /// out; a request resolved against a module an edit built resolves
    /// once that edit has landed.
    ///
    /// Load the invention the session played, as loaded, and replay before
    /// rendering, at the session's sample rate and block size: the render
    /// then matches what played sample for sample (see
    /// [`RequestLog::is_exact`](crate::RequestLog::is_exact) for what it
    /// cannot reproduce). Replay is by sample, not by beat. Replaces any
    /// replay in progress; loading an invention ends it. Fails, replaying
    /// nothing, when the log was played at another sample rate or block
    /// size, is out of time order, names a control not declared here, or
    /// holds a timed edit whose modules this engine's registry cannot build:
    /// the built-in types and the developments the loaded invention
    /// declares build, so a type the session's graph had from elsewhere
    /// does not. A request after an edit naming a control
    /// the edit did not leave counts as refused (see
    /// [`Self::replay_refused`]).
    pub fn replay(&mut self, log: &crate::RequestLog) -> Result<(), Box<dyn std::error::Error>> {
        self.replay = replay::Replay::default();
        let block_size = self.block_size();
        if (log.sample_rate, log.block_size) != (self.sample_rate, block_size) {
            return Err(format!(
                "the log was played at {} Hz in blocks of {}; this render is {} Hz in blocks of {}",
                log.sample_rate, log.block_size, self.sample_rate, block_size
            )
            .into());
        }
        let replay = {
            let surfaces = self.control_surfaces.lock().unwrap();
            let build = (&*self.registry, self.sample_rate);
            replay::Replay::resolve(log, &surfaces, build)?
        };
        if let Some(graph) = &self.graph {
            replay.check_clocks(&mut graph.lock().unwrap())?;
        }
        self.replay = replay;
        Ok(())
    }

    /// How many replayed requests the render refused so far (a value its
    /// control does not hold, a module gone, a development's undeclared alias
    /// refusing what its declared part took): none, for a log of this
    /// invention.
    pub fn replay_refused(&self) -> usize {
        self.replay.refused
    }

    /// Renders interleaved stereo frames into a caller-provided buffer.
    ///
    /// The buffer length must be even because output is written as
    /// `[left0, right0, left1, right1, ...]`.
    ///
    /// Samples are written as live playback sends them to the device:
    /// clamped to `-1.0..1.0` (the positive limit is the largest `f32`
    /// below 1.0) and never NaN or infinite. The output sinks turn a
    /// non-finite sample into silence and count it, as they do live; the
    /// master peak meter still reads the mix before the clamp.
    pub fn render_interleaved(
        &mut self,
        output: &mut [f32],
    ) -> Result<usize, Box<dyn std::error::Error>> {
        if !output.len().is_multiple_of(2) {
            return Err("output buffer length must be even".into());
        }

        let shared = self
            .graph
            .clone()
            .ok_or_else(|| "no invention loaded".to_string())?;
        let mut graph = shared.lock().unwrap();
        let _resting = RestingScope::enter(self.resting);
        let started = self.health.begin();
        let _retiring = self.retiring.enter(self.health.short());

        let frames_total = output.len() / 2;
        let block = graph.block_size.clamp(1, crate::MAX_BLOCK);
        let mut left = [0.0f32; crate::MAX_BLOCK];
        let mut right = [0.0f32; crate::MAX_BLOCK];

        let mut done = 0;
        while done < frames_total {
            let n = (frames_total - done).min(block);
            if let Some(watch) = &mut graph.end_watch {
                watch.begin();
            }
            // Split where a replayed request or edit is due, as the live
            // drain does. An edit lands through the offline edit path,
            // which takes the graph's lock itself.
            let mut at = 0;
            while at < n {
                let end = match self.replay.apply_due(&mut graph, n - at) {
                    replay::Next::Render(frames) => at + frames,
                    replay::Next::Edit => {
                        drop(graph);
                        if let Some(edit) = self.replay.take_edit() {
                            self.land_replayed(edit);
                        }
                        graph = shared.lock().unwrap();
                        continue;
                    }
                    // Written through its front door, which takes the
                    // graph's lock itself.
                    replay::Next::Payload => {
                        drop(graph);
                        self.replay_payload();
                        graph = shared.lock().unwrap();
                        continue;
                    }
                };
                graph.process_block(&mut left[at..end], &mut right[at..end]);
                at = end;
            }
            // Written as the device receives it: clamped and finite, after
            // the peak meter has read the mix.
            for k in 0..n {
                self.clamp_counts.count(left[k], right[k]);
                output[(done + k) * 2] = device_sample(left[k]);
                output[(done + k) * 2 + 1] = device_sample(right[k]);
            }
            done += n;
        }
        self.health.count_tails(&graph);
        drop(graph);
        self.health.end(started, frames_total);

        Ok(frames_total)
    }

    /// Sets the audio processing block size in frames (clamped to
    /// `[1, MAX_BLOCK]`). Larger blocks amortize per-call overhead; smaller
    /// blocks reduce control/feedback latency. Defaults to
    /// [`crate::DEFAULT_BLOCK_SIZE`].
    pub fn set_block_size(&self, block_size: usize) {
        if let Some(graph) = self.graph.as_ref() {
            graph.lock().unwrap().set_block_size(block_size);
        }
    }

    /// Returns the current audio processing block size in frames.
    pub fn block_size(&self) -> usize {
        self.graph
            .as_ref()
            .map(|graph| graph.lock().unwrap().block_size)
            .unwrap_or(crate::DEFAULT_BLOCK_SIZE)
    }

    /// Scans the most recently rendered block for a rising `ended` gate and
    /// returns the frame index (within that block) where the piece ended.
    ///
    /// `source` names the module whose `ended` output is authoritative; when
    /// `None`, every module exposing an `ended` output is watched and the
    /// earliest high frame wins ("the piece ends when any end gate fires" —
    /// name a source for multi-lane pieces with uneven lanes). `frames` is
    /// the number of valid frames in the last render call, which must not
    /// have exceeded one graph block for the scan to be frame-exact (the
    /// `ended` gate is latched, so a coarser host still cannot *miss* it —
    /// only land on a later frame). A block that processed in pieces (split
    /// by a replayed request, see [`Self::replay`], or by the graph at a
    /// scheduler's entry) is answered for whole, and a module another edit
    /// moved since the render still answers for what it rendered.
    ///
    /// Errors when no invention is loaded, when a named source does not
    /// exist or has no `ended` output, or when `source` is `None` and nothing
    /// in the graph exposes an `ended` output (the render would never stop).
    pub fn scan_end_gate(
        &self,
        source: Option<&str>,
        frames: usize,
    ) -> Result<Option<usize>, Box<dyn std::error::Error>> {
        let graph = self
            .graph
            .as_ref()
            .ok_or_else(|| "no invention loaded".to_string())?;
        let graph = graph.lock().unwrap();

        let mut earliest: Option<usize> = None;
        let mut candidates = 0usize;
        for (id, module) in graph.modules.iter() {
            if let Some(wanted) = source {
                if id != wanted {
                    continue;
                }
            }
            let module = module.module();
            let Some(port) = module.outputs().iter().position(|port| is_end_output(port)) else {
                if source.is_some() {
                    return Err(format!("module '{}' has no 'ended' output", id).into());
                }
                continue;
            };
            candidates += 1;
            // The watch saw every piece of the block; a module's buffers keep
            // only the last.
            let watched = graph.end_watch.as_ref().and_then(|watch| watch.rise(id));
            let rise = watched.unwrap_or_else(|| {
                let block = module.output_block(port);
                let n = frames.min(block.len());
                block[..n].iter().position(|&value| value > 0.5)
            });
            if let Some(frame) = rise.filter(|&frame| frame < frames) {
                earliest = Some(earliest.map_or(frame, |current| current.min(frame)));
            }
        }

        if candidates == 0 {
            return Err(match source {
                Some(wanted) => format!("unknown end source module '{}'", wanted).into(),
                None => "no module exposes an 'ended' output; the render would never stop \
                     (use a one_shot sequencer or an explicit duration)"
                    .to_string()
                    .into(),
            });
        }

        Ok(earliest)
    }

    /// Returns whether a one-shot playthrough has ended, observed via module
    /// controls (the same surface live playback uses; `scan_end_gate` is the
    /// frame-exact alternative for offline rendering).
    pub fn end_reached(&self, source: Option<&str>) -> Result<bool, String> {
        let surfaces = self.control_surfaces.lock().unwrap();
        super::runtime::end_reached_in(&surfaces, source)
    }

    /// Sets a runtime control on a module as a live front door does (see
    /// [`RuntimeSnapshot::set_control_with_intent`]): a performed gesture,
    /// coerced to the control's declared kind, refused when it is a number
    /// that is not finite, announced, and never recorded in the document.
    /// [`OrchestrationRuntime::set_control`], the trait's method of the same
    /// name, records it.
    pub fn set_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let perform = crate::ControlWriteIntent::Perform;
        (self.snapshot()).set_control_with_intent(module_id, key, value, perform)?;
        Ok(())
    }

    /// Gets a runtime control on a module.
    pub fn get_control(
        &self,
        module_id: &str,
        key: &str,
    ) -> Result<ControlValue, Box<dyn std::error::Error>> {
        let controls = self.control_surfaces.lock().unwrap();
        let control_surface = controls
            .get(module_id)
            .ok_or_else(|| format!("unknown module: {}", module_id))?;
        Ok(control_surface.get_control(key)?)
    }

    /// Lists the modules of the loaded graph.
    pub fn list_modules(&self) -> Vec<RuntimeModuleInfo> {
        self.snapshot().list_modules()
    }

    /// Lists the connections of the loaded graph.
    pub fn list_connections(&self) -> Vec<RuntimeConnectionInfo> {
        self.snapshot().list_connections()
    }

    /// Lists the controls of one module, or of every module that has any.
    pub fn list_controls(
        &self,
        module_id: Option<&str>,
    ) -> Result<Vec<(String, Vec<crate::ControlMeta>)>, GraphCommandError> {
        self.snapshot().list_controls(module_id)
    }

    fn install_runtime(&mut self, runtime: super::runtime::InventionRuntime) {
        self.replay = replay::Replay::default();
        self.scripts.stop_all();
        self.agents.stop_all();
        runtime.state.lock().unwrap().running = true;

        // An edit that landed is adopted first, so the surfaces it
        // activated are the ones retired.
        self.settle_timed_writes();
        if let Some(previous) = &self.graph {
            super::declared::retire_offline(previous, &self.control_surfaces);
        }
        // Once nothing can queue another to the graph it replaces.
        self.stop_timed_writes();
        *self.module_ports.lock().unwrap() = module_ports(&runtime.modules);
        let mut graph = SignalGraph::new(
            runtime.modules,
            runtime.sinks,
            runtime.routing,
            // Offline render has no sampler: a meter nobody drains, and no
            // spectrum ring.
            super::graph::MasterObservers::default(),
        );
        graph.set_sample_rate(self.sample_rate);
        graph.end_watch = Some(Default::default());
        // It plays the modules' tables, and takes timed writes.
        super::graph::offline_timed_requests(&mut graph);
        self.tap_notes(&mut graph);
        let graph = Arc::new(Mutex::new(graph));
        super::declared::bind_offline(&graph, &runtime.control_surfaces);
        self.graph = Some(graph);
        self.clamp_counts = levels::ClampCounts::default();
        self.health.loaded(self.sample_rate);
        self.registry = Arc::new(runtime.registry);
        self.state = runtime.state;
        // Adopt the runtime's directory (rather than copying its contents)
        // so schedulers attached at build time keep resolving against the
        // live map. Stale snapshots of the previous invention keep the old
        // directory, matching how `state` is replaced above.
        self.control_surfaces = runtime.control_surfaces;
        if let Some(controller) = self.controller() {
            self.scripts.start_all(controller.clone());
            self.agents.start_all(controller);
        }
    }
}

impl OrchestrationRuntime for RenderEngine {
    fn status(&self) -> RuntimeStatus {
        RenderEngine::status(self)
    }

    fn list_modules(&self) -> Vec<RuntimeModuleInfo> {
        self.snapshot().list_modules()
    }

    fn list_connections(&self) -> Vec<RuntimeConnectionInfo> {
        self.snapshot().list_connections()
    }

    fn list_controls(
        &self,
        module_id: Option<&str>,
    ) -> Result<Vec<(String, Vec<crate::ControlMeta>)>, GraphCommandError> {
        self.snapshot().list_controls(module_id)
    }

    fn get_control(&self, module_id: &str, key: &str) -> Result<ControlValue, GraphCommandError> {
        self.snapshot().get_control(module_id, key)
    }

    fn set_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<(), GraphCommandError> {
        self.snapshot().set_control(module_id, key, value)
    }

    fn set_control_with_intent(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        intent: crate::ControlWriteIntent,
    ) -> Result<(), GraphCommandError> {
        self.snapshot()
            .set_control_with_intent(module_id, key, value, intent)
    }
}

#[cfg(test)]
mod authored_tests;
#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod batch_writes_tests;
#[cfg(test)]
mod clamp_tests;
#[cfg(test)]
mod edit_state_tests;
#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod end_tests;
#[cfg(test)]
mod flush_tests;
#[cfg(test)]
mod levels_tests;
#[cfg(test)]
mod planned_tests;
#[cfg(test)]
mod remap_tests;
#[cfg(test)]
mod retarget_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timed_batch_write_tests;
#[cfg(test)]
mod timed_edit_race_tests;
#[cfg(test)]
mod timed_edit_tests;
#[cfg(test)]
mod timed_write_tests;
#[cfg(test)]
mod view_reading_tests;
#[cfg(test)]
mod writes_only_batch_tests;
