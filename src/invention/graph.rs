//! Signal processing graph with pre-computed topological processing order.
//!
//! # Architecture Overview
//!
//! ## Signal Routing
//!
//! The system uses **named ports** for connections:
//! - Each module declares its inputs/outputs via the `Module` trait
//! - Connections specify port names: `{"from": "clock", "from_port": "beat", "to": "adsr", "to_port": "gate"}`
//! - All signals are f32 values - modules interpret them based on which port receives them
//!
//! ## Processing Order
//!
//! The system uses a **topological sort** computed when the graph topology changes:
//!
//! 1. **Topo sort** - DFS-based sort determines dependency order (runs only on topology change)
//! 2. **Linear iteration** - Each sample iterates the sorted order, setting inputs from upstream outputs
//! 3. **No recursion** - All modules processed in a single pass with zero per-sample allocations
//! 4. **Cycle handling** - Back-edges are skipped during DFS; those edges read one-sample-delayed values
//! 5. **Mix outputs** - Combine all sink outputs and return the final sample
//!
//! ## Routing Compilation
//!
//! At topology change we compile the string-keyed edge list into index-based
//! `CompiledRoute`s. The hot path then traverses `Vec<Vec<CompiledRoute>>` and
//! `IndexMap::get_index`/`get_index_mut` (both O(1) vector access) — no
//! `HashMap` string hashing per sample.
//!
//! ## Why IndexMap?
//!
//! **CRITICAL**: We use `IndexMap` instead of `HashMap` for deterministic iteration order.
//!
//! - HashMap has non-deterministic iteration order in Rust (depends on internal hash state)
//! - This caused race conditions where ADSR envelopes would work ~50% of the time
//! - IndexMap preserves insertion order (order from JSON definition), ensuring consistent behavior
//! - While the dependency graph handles ordering for connected modules, IndexMap ensures
//!   tie-breaking (when multiple valid orders exist) is deterministic across runs

use indexmap::IndexMap;
use std::sync::Arc;

use crate::control_request::Transport;
use crate::modules::AudioDiagnostics;
#[cfg(test)]
use crate::GraphModule;
use crate::MAX_BLOCK;

use super::runtime::ModuleInstance;

mod beats;
pub(crate) mod chunks;
mod clock_steps;
mod compile;
mod conditions;
mod edges;
pub(crate) mod ended;
mod master;
pub(crate) mod notes;
mod offline_edits;
mod offline_timed;
mod onsets;
mod pause;
mod process;
mod publication;
mod releases;
mod requests;
pub(crate) mod scc;
mod staging;
pub(crate) mod taps;
mod unwind;

pub use chunks::{feedback_chunks, set_feedback_chunks, FEEDBACK_CHUNKS_ENV};
pub(crate) use compile::{compile_topology, CompiledTopology, TopologyFacts};
pub use master::MasterLevels;
pub(crate) use master::MasterObservers;
pub(crate) use offline_edits::{LandedEdit, WaitingEdit};
pub(crate) use offline_timed::{
    offline_timed_requests, settle_offline, AuthoredWrite, OfflineRequests, OfflineSettled,
    OfflineWrite, SettledWrite,
};
pub(crate) use publication::{
    vacant, AudioLink, Fate, Handover, InputWrite, Publication, SurvivorRemap, MAX_INPUT_PORT_NAME,
    MAX_INSTALLS_PER_BLOCK, TIMED_EDIT_MODULE,
};
#[cfg(test)]
pub(crate) use requests::link_requests;
#[cfg(test)]
pub(crate) use requests::offline_requests;
pub(crate) use requests::RequestDrain;

/// An incremental mutation applied directly to a graph no audio thread owns,
/// for tests. A live graph changes only by publication, and an offline
/// render's through the same change (see `publish::edit_offline`).
#[cfg(test)]
pub(crate) enum GraphCommand {
    /// Add a new module to the graph (overwrites if duplicate ID).
    AddModule {
        module_id: String,
        module: ModuleInstance,
    },
    /// Remove a module from the graph (fire-and-forget).
    RemoveModule { module_id: String },
    /// Add a connection between two modules.
    AddConnection {
        from_module: String,
        from_port: String,
        to_module: String,
        to_port: String,
    },
}

/// A single routing connection in the signal graph, by module name.
///
/// This is the authoritative string-keyed form used for topology-change
/// operations. The hot path uses [`CompiledRoute`] instead.
#[derive(Debug, Clone)]
pub(crate) struct RoutingConnection {
    pub(crate) from_module: String,
    pub(crate) from_port: String,
    pub(crate) to_module: String,
    pub(crate) to_port: String,
}

/// A pre-compiled route used on the audio hot path.
///
/// `from_module` indexes into the graph's `IndexMap<String, ModuleInstance>`
/// (via `get_index`/`get_index_mut`). Port indices are resolved at topology
/// change via `Module::input_port_index` / `output_port_index`, so the hot
/// path does no string hashing or matching.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CompiledRoute {
    pub(crate) from_module: usize,
    pub(crate) from_port: usize,
    pub(crate) to_port: usize,
    /// True if this edge is a feedback (back) edge within a strongly-connected
    /// component: the destination reads the source's *previous* sample
    /// (one-sample delay), exactly mirroring the legacy per-sample behavior.
    pub(crate) delayed: bool,
}

/// A group of modules processed together, in topological order of the
/// strongly-connected-component condensation.
///
/// A trivial, acyclic group (`feedback == false`, single member) is processed a
/// whole block at a time — the fast path. A feedback group (a real cycle, or a
/// self-loop) is processed sample-by-sample so that back-edges observe a
/// one-sample delay, preserving feedback fidelity regardless of block size.
#[derive(Debug, Clone)]
pub(crate) struct ProcessGroup {
    /// Member module indices, ordered by their position in `process_order`.
    pub(crate) members: Vec<usize>,
    /// Whether this group contains a feedback cycle (or self-loop).
    pub(crate) feedback: bool,
    /// How a feedback group runs in chunks when every cycle passes through
    /// a declared delay (see [`chunks`]); `None` runs it sample by sample.
    pub(crate) chunks: Option<chunks::Chunks>,
}

/// The signal processing graph for modular routing.
pub(crate) struct SignalGraph {
    /// All modules in the graph (including sinks).
    pub(crate) modules: IndexMap<String, ModuleInstance>,
    /// Sink modules that drive processing and collect output (by module id).
    pub(crate) sinks: Vec<String>,
    /// Authoritative edge list — updated by topology-change commands.
    pub(crate) edges: Vec<RoutingConnection>,
    /// Samples processed since the graph was created: the engine's sample
    /// transport, which timed requests are scheduled on. Published to
    /// control threads through [`Self::transport`] after every block.
    pub(crate) current_sample: u64,
    /// Where the audio thread publishes [`Self::current_sample`].
    pub(crate) transport: Arc<Transport>,
    /// The live graph's link to its publisher; `None` for offline render.
    pub(crate) link: Option<AudioLink>,
    /// The live graph's control requests; `None` for offline render.
    pub(crate) requests: Option<RequestDrain>,
    /// Where an offline render's timed requests are submitted, and what
    /// became of each (see [`offline_timed`]); `None` for a live graph.
    pub(crate) offline: Option<Box<offline_timed::OfflineRequests>>,
    /// Applies requests in tests, in place of the modules' own `apply`.
    #[cfg(test)]
    pub(crate) request_hook: Option<requests::RequestHook>,
    /// Pre-computed topological processing order as module indices. Used for
    /// intra-SCC member ordering and back-edge classification.
    pub(crate) process_order: Vec<usize>,
    /// Pre-compiled routes indexed by destination module index.
    /// `compiled_routes[i]` is the list of edges feeding the i-th module.
    pub(crate) compiled_routes: Vec<Vec<CompiledRoute>>,
    /// Distinct connected input port indices per module. The hot path zeros
    /// these before summing routes, so multiple sources into one port mix
    /// (e.g. several voices into a DAC `audio` port). Recompiling compares
    /// it by index to keep unconnected inputs, so it is emptied whenever a
    /// module is added or removed outside a publication.
    pub(crate) connected_in_ports: Vec<Vec<usize>>,
    /// Process groups (SCC condensation) in topological order.
    pub(crate) process_groups: Vec<ProcessGroup>,
    /// The process group each module index is in.
    pub(crate) group_of: Vec<usize>,
    /// The segment being processed, and how far (see [`conditions`]).
    pub(crate) segment: conditions::Segment,
    /// Sink module indices, cached for the hot path.
    pub(crate) sink_indices: Vec<usize>,
    /// Per-module output block buffers, port-major with stride `block_capacity`:
    /// `out_bufs[module][port * block_capacity + frame]`. The single shared
    /// surface every route reads from, so full-block and sample-by-sample
    /// processing interoperate.
    pub(crate) out_bufs: Vec<Vec<f32>>,
    /// Final sample of the previous block for each module output port, used by
    /// one-sample-delayed feedback reads at frame 0 of the next block.
    pub(crate) out_prev: Vec<Vec<f32>>,
    /// Output port count per module (parallel to module index).
    pub(crate) out_counts: Vec<usize>,
    /// Allocated per-port frame capacity of `out_bufs` (equals `block_size`).
    pub(crate) block_capacity: usize,
    /// Each module's ordering-only edges as compiled (see
    /// [`CompiledTopology::ordering`]).
    pub(crate) ordering: Vec<Vec<String>>,
    /// Whether a publication installed the topology, compiled from the
    /// publisher's mirror: a recompile in place then keeps its ordering
    /// (see [`Self::recompile`]). A command applied in place forgets it.
    pub(crate) published: bool,
    /// Whether feedback groups run in chunks where they can (see
    /// [`chunks`]): the switch as the topology was defined, by a load or a
    /// command applied in place, or as a publication compiled it.
    pub(crate) chunked: bool,
    /// Configurable processing block size in frames (always `<= MAX_BLOCK`).
    pub(crate) block_size: usize,
    /// Flag indicating topology changed and derived state needs recomputation.
    pub(crate) topo_dirty: bool,
    /// The modules or their routes changed since the request drain last
    /// looked for the modules' tables (see `beats`).
    pub(crate) tables_stale: bool,
    /// The modules or their routes changed since the modules measuring a
    /// clock input were told its step length (see `clock_steps`).
    pub(crate) clock_steps_stale: bool,
    /// What the development instances resting in it owed through the last
    /// block (see `crate::invention::development::rest::budget`).
    pub(crate) warm_owed: u64,
    /// Tails retired by the modules installed edits replaced or removed,
    /// each counting the tails it retired since it was built: the graph
    /// keeps what they took with them (see `render_health::GraphCounts`).
    pub(crate) tails_retired_gone: u64,
    /// The sum of every clock's tempo-change count when the modules
    /// measuring a clock input were last told its step length.
    pub(crate) tempo_changes_seen: u64,
    /// The publication of an immediate edit while the requests due as it
    /// installs apply (see `requests`); none otherwise.
    pub(crate) installing: Option<Box<Publication>>,
    /// A render panicked: every later block renders silence and touches
    /// nothing (see `unwind`).
    pub(crate) failed: bool,
    /// The publication an edit installing held as a render panicked, kept
    /// for teardown (see `unwind`).
    pub(crate) unwound: Option<Box<Publication>>,
    /// Payloads and other values a render dropped as it panicked, kept for
    /// teardown (see `unwind`).
    pub(crate) caught: [Option<crate::payload::Retired>; crate::payload::CAUGHT],
    /// An offline render's graph that a new render replaced: no module is
    /// added to it or removed from it again (see `declared::retire_offline`).
    pub(crate) retired: bool,
    /// Edits an offline render installed in place (see
    /// `publish::edit_offline`): a payload resolved against the surfaces
    /// before one is stale.
    pub(crate) offline_edits: u64,
    /// Observers of the mixed master output (peak meter, spectrum tap), fed
    /// once per block for off-thread samplers to read.
    pub(crate) master: MasterObservers,
    /// The audio backend's diagnostics, where an install that falls back to
    /// recompiling on the audio thread is counted. `None` for offline render
    /// and backends without diagnostics.
    pub(crate) diagnostics: Option<Arc<AudioDiagnostics>>,
    /// Where an offline render's `ended` gates rose; `None` for a live graph.
    pub(crate) end_watch: Option<ended::EndWatch>,
    /// The modules whose notes the audio thread reports (see [`notes`]).
    pub(crate) note_taps: notes::NoteTaps,
    /// Where it reports them; `None` for an offline render that follows
    /// no notes.
    pub(crate) note_out: Option<notes::NoteOut>,
    /// The keys an offline render that follows notes taps an edit's
    /// modules with (see `publish::edit_offline`); `None` otherwise, a live
    /// graph's publisher keeping its own.
    pub(crate) note_keys: Option<Arc<crate::invention::notes::NoteKeys>>,
    /// The module outputs views tap (see [`taps`]); `None` for offline
    /// render.
    pub(crate) output_taps: Option<taps::OutputTaps>,
    /// Unpatched inputs gliding to rest (see [`releases`]).
    pub(crate) releases: releases::Releases,
    /// Cables patched into audio inputs ramping in (see [`onsets`]).
    pub(crate) onsets: onsets::Onsets,
    /// Where it stands between playing and paused (see [`pause`]).
    pub(crate) pause: pause::Pause,
}

impl SignalGraph {
    /// Creates a graph over `modules` and `edges` with empty derived state.
    /// The topology is compiled on the first processed block unless
    /// [`Self::recompile`] runs first.
    pub(crate) fn new(
        modules: IndexMap<String, ModuleInstance>,
        sinks: Vec<String>,
        edges: Vec<RoutingConnection>,
        master: MasterObservers,
    ) -> Self {
        Self {
            modules,
            sinks,
            edges,
            current_sample: 0,
            transport: Arc::new(Transport::new()),
            link: None,
            offline: None,
            requests: None,
            #[cfg(test)]
            request_hook: None,
            process_order: Vec::new(),
            compiled_routes: Vec::new(),
            connected_in_ports: Vec::new(),
            process_groups: Vec::new(),
            group_of: Vec::new(),
            segment: Default::default(),
            sink_indices: Vec::new(),
            out_bufs: Vec::new(),
            out_prev: Vec::new(),
            out_counts: Vec::new(),
            block_capacity: 0,
            ordering: Vec::new(),
            published: false,
            chunked: feedback_chunks(),
            block_size: crate::DEFAULT_BLOCK_SIZE,
            topo_dirty: true,
            tables_stale: true,
            clock_steps_stale: true,
            warm_owed: 0,
            tails_retired_gone: 0,
            tempo_changes_seen: 0,
            installing: None,
            failed: false,
            unwound: None,
            caught: Default::default(),
            retired: false,
            offline_edits: 0,
            master,
            diagnostics: None,
            end_watch: None,
            note_taps: Default::default(),
            note_out: None,
            note_keys: None,
            output_taps: None,
            releases: Default::default(),
            onsets: Default::default(),
            pause: Default::default(),
        }
    }

    pub(crate) fn ensure_process_order(&mut self) {
        self.drain_link();
        self.take_offline();
        if self.topo_dirty {
            self.recompile();
        }
    }

    /// Sets the processing block size (clamped to `[1, MAX_BLOCK]`) and marks
    /// derived buffers for reallocation. Not the audio hot path.
    pub(crate) fn set_block_size(&mut self, block_size: usize) {
        let block_size = block_size.clamp(1, MAX_BLOCK);
        if block_size != self.block_size {
            self.block_size = block_size;
            self.topo_dirty = true;
        }
    }

    /// Applies a single command to a graph no audio thread owns. Allocates.
    #[cfg(test)]
    pub(crate) fn apply_command(&mut self, cmd: GraphCommand) {
        self.published = false;
        self.chunked = feedback_chunks();
        match cmd {
            GraphCommand::AddModule { module_id, module } => {
                let is_sink = matches!(module, GraphModule::Sink(_));
                self.modules.insert(module_id.clone(), module);
                self.connected_in_ports.clear();
                if is_sink && !self.sinks.contains(&module_id) {
                    self.sinks.push(module_id);
                }
                self.topo_dirty = true;
            }
            GraphCommand::RemoveModule { module_id } => {
                // Keep the remaining modules in order, as a publication
                // does: the delayed edge inside a feedback group follows
                // module order.
                self.modules.shift_remove(&module_id);
                self.connected_in_ports.clear();
                self.sinks.retain(|id| id != &module_id);
                self.edges
                    .retain(|e| e.from_module != module_id && e.to_module != module_id);
                self.topo_dirty = true;
            }
            GraphCommand::AddConnection {
                from_module,
                from_port,
                to_module,
                to_port,
            } => {
                self.edges.push(RoutingConnection {
                    from_module,
                    from_port,
                    to_module,
                    to_port,
                });
                self.topo_dirty = true;
            }
        }
    }

    /// Returns the current processing order as module names (for testing).
    #[cfg(test)]
    fn process_order_names(&self) -> Vec<String> {
        self.process_order
            .iter()
            .filter_map(|&idx| self.modules.get_index(idx).map(|(k, _)| k.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests;
