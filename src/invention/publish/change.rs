//! Preparing a structural change off the audio thread.
//!
//! A [`GraphChange`] applies edits to a working copy of the publisher's
//! mirror, building instances and validating as it goes. Nothing visible
//! changes: not the audio graph, the runtime's mirrors, its control surfaces,
//! or its document. [`GraphChange::prepare`] then compiles the complete next
//! topology into a [`PreparedChange`] that only needs publishing.

use indexmap::IndexMap;
use std::any::Any;
use std::sync::Arc;

use crate::invention::declared::Route;
use crate::invention::development::carry::{carry_over, keep_over};
use crate::invention::edits::refusals::{already_connected, Refusal};
use crate::invention::graph::{Origin, Publication, Renarrowed, RoutingConnection};
use crate::invention::load_warnings;
use crate::invention::orchestration::ModulePorts;
use crate::invention::piece_controls::{Arriving, PieceChange, PieceDeclared};
use crate::invention::publish::rebind::Packed;
use crate::invention::runtime::{ControlSurfaceInstance, GraphCommandError, ModuleInstance};
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::shown_controls::ranges::build_within;
use crate::invention::shown_controls::ShownControl;
use crate::invention::state::RuntimeModuleInfo;
use crate::modules::control_scheduler::{
    attach_from_handle_resolving, SurfaceDirectory, CONTROL_SCHEDULER_TYPE_ID,
};
use crate::ModuleRegistry;

mod compile;
mod mirror;
mod offline;
mod order;
mod piece;
mod ramp_room;
mod rebind;
#[cfg(test)]
mod tests;
mod timelines;

use compile::{build_publication, MirrorFacts};
pub(super) use mirror::payload_to_carried;
pub(crate) use mirror::{kept_by_swap, MirrorModule, TopologyMirror};
pub(super) use offline::{commit_offline, prepare_offline, OfflinePrepared};
pub(crate) use offline::{edit_offline, edit_offline_adopting};
pub(super) use piece::own_touched;
pub(super) use rebind::scheduler_controls;
pub(crate) use rebind::Rescheduling;

/// Control-surface directory contents, keyed by module id.
pub(crate) type SurfaceMap = IndexMap<String, ControlSurfaceInstance>;

/// A module built for a change: its instance (until prepared), what the
/// mirrors record for it, and what it hands back to the caller.
pub(crate) struct BuiltModule {
    /// Taken when the change is prepared (or by offline render's direct
    /// edits).
    pub(crate) instance: Option<ModuleInstance>,
    pub(crate) info: RuntimeModuleInfo,
    pub(crate) module: MirrorModule,
    pub(crate) surface: Option<ControlSurfaceInstance>,
    pub(crate) handles: Vec<(String, Arc<dyn Any + Send + Sync>)>,
    /// The control writes made through its setters once built, in order
    /// (an edit batch's to a module it builds), so the request log can
    /// make them again.
    pub(crate) writes: Vec<(String, crate::ControlValue)>,
    /// The entries it was built within the ranges of.
    pub(crate) ranges: Vec<ShownControl>,
    /// What building it set aside without refusing it (a development's
    /// starting value its control refuses), each naming the module.
    pub(crate) warnings: Vec<String>,
    /// It takes over the running instance it replaces, which keeps playing
    /// in it (see [`GraphChange::upsert_carried`]).
    pub(crate) carried: bool,
    /// It takes over the inner modules of the running instance it replaces
    /// that its change left as they were, playing on with that instance's
    /// notes but not its values (see [`GraphChange::upsert_kept`]).
    pub(crate) kept: bool,
}

impl BuiltModule {
    /// How the module map of the publication that installs it says it is
    /// filled. The piece's own controls take over from those that played, if
    /// any did.
    fn origin(&self) -> Origin {
        match (self.carried || self.module.piece.is_some(), self.kept) {
            (true, _) => Origin::Carried,
            (false, true) => Origin::Kept,
            (false, false) => Origin::Built,
        }
    }

    /// Whether its control `key` is a payload (a sample a development's
    /// voices play), which an instance taking over seeds no voice it adds
    /// with: they keep the one they were built with.
    pub(crate) fn takes_payload(&self, key: &str) -> bool {
        let declaration = self
            .surface
            .as_ref()
            .and_then(|surface| surface.declaration(key));
        declaration
            .is_some_and(|d| matches!(d.decl.kind, crate::control_request::DeclKind::Payload))
    }
}

/// A structural change being prepared against a snapshot of the mirror.
pub(crate) struct GraphChange {
    pub(crate) base_generation: u64,
    mirror: TopologyMirror,
    surfaces: SurfaceMap,
    directory: SurfaceDirectory,
    /// Edits that changed the working topology.
    edits: usize,
    built: IndexMap<String, BuiltModule>,
    /// The ranges it changes on modules that play on (see [`Self::narrow`]).
    ranges: Vec<ShownControl>,
    /// What the piece declares of its own controls: as it plays until the
    /// change settles it (see `change::piece`).
    piece: Option<Arc<PieceDeclared>>,
    /// What a change that adopts a document makes of them.
    declaring: Option<PieceChange>,
    arriving: Arriving,
    /// Modules an upsert replaced or a remove took out. They are kept, not
    /// dropped in place, so a change edited under the publisher lock can
    /// drop them after releasing it.
    discarded: Vec<BuiltModule>,
    /// What surviving schedulers re-resolve for.
    rescheduling: Rescheduling,
    /// Control targets a live schedule write leaves its scheduler writing
    /// (see [`Self::retarget`]), ahead of its surface reporting them.
    retargets: order::Targets,
    /// The most ramps at once a live schedule write leaves its scheduler
    /// running (see [`Self::write_ramps`]), ahead of its surface recording
    /// it.
    ramps_written: IndexMap<String, usize>,
    block_size: usize,
}

impl GraphChange {
    /// A change of nothing yet to the topology `mirror` holds, published as
    /// generation `base_generation` (unused offline, where nothing else
    /// publishes), its new modules built against the surfaces in
    /// `directory` and rendering blocks of `block_size`.
    pub(crate) fn new(
        base_generation: u64,
        mirror: TopologyMirror,
        directory: SurfaceDirectory,
        block_size: usize,
    ) -> Self {
        let surfaces = directory.lock().unwrap().clone();
        let piece = mirror.modules.get(PIECE).and_then(|m| m.piece.clone());
        Self {
            base_generation,
            mirror,
            piece,
            declaring: None,
            arriving: Arriving::default(),
            surfaces,
            directory,
            edits: 0,
            built: IndexMap::new(),
            ranges: Vec::new(),
            discarded: Vec::new(),
            rescheduling: Rescheduling::default(),
            retargets: order::Targets::new(),
            ramps_written: IndexMap::new(),
            block_size,
        }
    }

    /// Whether the working topology has a module `id`: where the piece's
    /// own controls play is none of the piece's.
    pub(crate) fn contains(&self, id: &str) -> bool {
        let module = self.mirror.modules.get(id);
        module.is_some_and(|module| module.piece.is_none())
    }

    /// [`Self::build_within`] no ranges.
    #[cfg(test)]
    pub(crate) fn build(
        registry: &ModuleRegistry,
        sample_rate: u32,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<BuiltModule, GraphCommandError> {
        Self::build_within(registry, sample_rate, (id, module_type, config), &[])
    }

    /// Builds a module instance without adding it: its id, type and config,
    /// and the entries of the piece's list that narrow its controls (see
    /// [`Invention::ranges_of`](crate::Invention::ranges_of)).
    pub(crate) fn build_within(
        registry: &ModuleRegistry,
        sample_rate: u32,
        (id, module_type, config): (&str, &str, &serde_json::Value),
        ranges: &[ShownControl],
    ) -> Result<BuiltModule, GraphCommandError> {
        if !registry.has_type(module_type) {
            return Err(GraphCommandError::UnknownModuleType(
                module_type.to_string(),
            ));
        }
        let (result, warnings) = load_warnings::collected(|| {
            let (spec, build) = ((module_type, config), ModuleRegistry::build);
            build_within(registry, spec, sample_rate, ranges, build)
                .map_err(|e| GraphCommandError::ModuleBuildFailed(format!("module '{id}': {e}")))
        });
        let result = result?;
        let warnings: Vec<String> = warnings
            .into_iter()
            .map(|mut warning| {
                warning.modules.insert(0, id.to_string());
                warning.to_string()
            })
            .collect();
        if !load_warnings::collecting() {
            for warning in &warnings {
                eprintln!("Warning: {warning}");
            }
        }
        Ok(BuiltModule {
            module: MirrorModule::of(&result.module),
            instance: Some(result.module),
            info: RuntimeModuleInfo {
                id: id.to_string(),
                module_type: module_type.to_string(),
                config: config.clone(),
                name: None,
            },
            surface: result.control_surface,
            handles: result.handles,
            writes: Vec::new(),
            ranges: ranges.to_vec(),
            warnings,
            carried: false,
            kept: false,
        })
    }

    /// Adds `module` as `id`, or replaces the module with that id in place.
    /// Connections to ports the new module lacks are dropped.
    pub(crate) fn upsert(&mut self, id: &str, module: BuiltModule) {
        self.mirror.upsert(id, module.module.clone());
        match &module.surface {
            Some(surface) => {
                self.surfaces.insert(id.to_string(), surface.clone());
            }
            None => {
                self.surfaces.shift_remove(id);
            }
        }
        if let Some(replaced) = self.built.insert(id.to_string(), module) {
            self.discarded.push(replaced);
        }
        self.rescheduling.touched.insert(id.to_string());
        self.edits += 1;
    }

    /// The modules it rebuilds taking over the instance they replace, so
    /// far (see [`Self::upsert_carried`]).
    pub(crate) fn carried(&self) -> impl Iterator<Item = &str> {
        let carried = self.built.iter().filter(|(_, module)| module.carried);
        carried.map(|(id, _)| id.as_str())
    }

    /// [`Self::upsert`] in place of running module `id`, for a change
    /// planned as a count-only change of it (see
    /// `crate::invention::reload::count_only`): `module` then takes over
    /// that running instance as it installs, and its surface reads the
    /// voices it takes over (see `crate::invention::development::carry`).
    /// Rebuilt fresh, as by `upsert`, when it cannot.
    pub(crate) fn upsert_carried(&mut self, id: &str, mut module: BuiltModule) {
        module.carried = self.hand_over(id, &mut module, carry_over);
        self.upsert(id, module);
    }

    /// [`Self::upsert`] in place of running module `id`, for a change
    /// planned to keep the inner modules it leaves of it (see
    /// `crate::invention::reload::ReloadPlan::kept`): `module` then takes
    /// them over as it installs (see
    /// `crate::invention::development::carry::keep_over`). Rebuilt fresh,
    /// as by `upsert`, when it cannot.
    pub(crate) fn upsert_kept(&mut self, id: &str, mut module: BuiltModule) {
        module.kept = self.hand_over(id, &mut module, keep_over);
        self.upsert(id, module);
    }

    /// Readies `module` to take over from running module `id` by `hand`,
    /// and returns whether it can: not from one the change itself built.
    fn hand_over(
        &self,
        id: &str,
        module: &mut BuiltModule,
        hand: fn(
            &mut ModuleInstance,
            &mut Option<ControlSurfaceInstance>,
            &ControlSurfaceInstance,
        ) -> bool,
    ) -> bool {
        let running = (self.surfaces.get(id)).filter(|_| !self.built.contains_key(id));
        match (running, module.instance.as_mut()) {
            (Some(running), Some(instance)) => hand(instance, &mut module.surface, running),
            _ => false,
        }
    }

    /// [`Self::upsert`] in place of an existing module, returning the
    /// connections it drops: those touching the module through a port
    /// `module` lacks (see [`kept_by_swap`]), in the order the change held
    /// them. With `carry`, `module` takes over the running instance (see
    /// [`Self::upsert_carried`]).
    pub(crate) fn swap(
        &mut self,
        id: &str,
        module: BuiltModule,
        carry: bool,
    ) -> Vec<RoutingConnection> {
        let ports = &module.module.ports;
        let dropped = (self.mirror.edges.iter())
            .filter(|edge| !kept_by_swap(id, ports, edge))
            .cloned()
            .collect();
        match carry {
            true => self.upsert_carried(id, module),
            false => self.upsert(id, module),
        }
        dropped
    }

    /// Has `entry` narrow its control of a module that plays on, or lift
    /// what narrows it, as the change installs (see
    /// [`Renarrowed`](crate::invention::graph::Renarrowed)). Its range was
    /// checked against the control (see `shown_controls::ranges`); one the
    /// module lacks is not narrowed. Makes room for it now.
    pub(crate) fn narrow(&mut self, entry: &ShownControl) {
        if let Some(surface) = self.surfaces.get(&entry.module) {
            surface.make_range_room();
            self.ranges.push(entry.clone());
            self.edits += 1;
        }
    }

    /// The ranges it changes, as its publication takes them.
    fn renarrowed(&self) -> Vec<Renarrowed> {
        let resolve = |entry: &ShownControl| {
            let surface = self.surfaces.get(&entry.module)?;
            Some(Renarrowed {
                module_idx: self.mirror.modules.get_index_of(&entry.module)?,
                control: surface.declaration(&entry.control)?.index,
                range: entry
                    .range
                    .map(|range| (range.min as f32, range.max as f32)),
                reached: surface.automation(&entry.control),
            })
        };
        self.ranges.iter().filter_map(resolve).collect()
    }

    /// Takes the modules this change's upserts and removes displaced, for
    /// the caller to drop where it chooses.
    pub(crate) fn take_discarded(&mut self) -> Vec<BuiltModule> {
        std::mem::take(&mut self.discarded)
    }

    /// Removes module `id` and its connections; a missing id is a no-op.
    pub(crate) fn remove(&mut self, id: &str) {
        if self.contains(id) {
            if let Some(removed) = self.built.shift_remove(id) {
                self.discarded.push(removed);
            }
            self.mirror.remove(id);
            self.surfaces.shift_remove(id);
            self.rescheduling.touched.insert(id.to_string());
            self.edits += 1;
        }
    }

    /// Connects an output port to an input port after validating both ends.
    /// Refuses two that are connected already: a second cable would sum with
    /// the first, and play its source at twice the level.
    pub(crate) fn connect(&mut self, edge: RoutingConnection) -> Result<(), GraphCommandError> {
        let (from, from_port) = (edge.from_module.as_str(), edge.from_port.as_str());
        let (to, to_port) = (edge.to_module.as_str(), edge.to_port.as_str());
        if self.has_edge((from, from_port), (to, to_port)) {
            let Refusal(_, message) = already_connected(from, from_port, to, to_port);
            return Err(GraphCommandError::AlreadyConnected(message));
        }
        self.connect_listed(edge)
    }

    /// Connects as [`Self::connect`] does, for a cable of a document's list:
    /// one it lists twice plays twice, as it does when the document loads.
    pub(crate) fn connect_listed(
        &mut self,
        edge: RoutingConnection,
    ) -> Result<(), GraphCommandError> {
        self.mirror.check_edge(&edge)?;
        self.mirror.edges.push(edge);
        self.edits += 1;
        Ok(())
    }

    /// The control surfaces of the working topology, by module id: the
    /// directory the change leaves once it commits.
    pub(crate) fn surfaces(&self) -> &SurfaceMap {
        &self.surfaces
    }

    /// Whether the working topology connects the output `from`, a module and
    /// its port, to the input `to`.
    pub(crate) fn has_edge(&self, from: (&str, &str), to: (&str, &str)) -> bool {
        (self.mirror.edges.iter()).any(|edge| {
            (edge.from_module.as_str(), edge.from_port.as_str()) == from
                && (edge.to_module.as_str(), edge.to_port.as_str()) == to
        })
    }

    /// The port names of module `id` in the working topology.
    pub(crate) fn ports(&self, id: &str) -> Option<&ModulePorts> {
        self.mirror.modules.get(id).map(|module| &module.ports)
    }

    /// Removes a connection if present.
    pub(crate) fn disconnect(&mut self, edge: RoutingConnection) {
        let before = self.mirror.edges.len();
        self.mirror.edges.retain(|e| !same_edge(e, &edge));
        if self.mirror.edges.len() != before {
            self.edits += 1;
        }
    }

    /// Removes every connection, for a change that then makes exactly the
    /// ones it keeps, in order.
    pub(crate) fn disconnect_all(&mut self) {
        if !self.mirror.edges.is_empty() {
            self.mirror.edges.clear();
            self.edits += 1;
        }
    }

    /// Removes every connection touching module `id`.
    pub(crate) fn disconnect_module(&mut self, id: &str) {
        let touching: Vec<RoutingConnection> = self
            .mirror
            .edges
            .iter()
            .filter(|e| e.from_module == id || e.to_module == id)
            .cloned()
            .collect();
        for edge in touching {
            self.disconnect(edge);
        }
    }

    /// Attaches new schedulers against the directory as the change will
    /// leave it, checks that surviving schedulers targeting a module the
    /// change rebuilds or removes still resolve (see [`Rescheduling`]),
    /// prepares each new instance for publication (see
    /// [`crate::Module::prepare_for_publication`]), then compiles the
    /// complete next topology. Fails, with nothing visible changed, when a
    /// schedule cannot resolve, a survivor's included.
    pub(crate) fn prepare(mut self) -> Result<PreparedChange, GraphCommandError> {
        self.attach()?;
        Ok(self.compile())
    }

    /// The fallible part of [`Self::prepare`]: attaches new schedulers and
    /// checks surviving ones, which the commit re-resolves again under the
    /// publisher.
    /// On failure the change, and every instance it built, is still the
    /// caller's to drop where it chooses.
    pub(crate) fn attach(&mut self) -> Result<(), GraphCommandError> {
        self.settle_piece()?;
        if self.edits == 0 {
            return Ok(());
        }
        for (id, module) in &self.built {
            if module.info.module_type != CONTROL_SCHEDULER_TYPE_ID {
                continue;
            }
            let handle = module
                .handles
                .iter()
                .find(|(name, _)| name == "controls")
                .map(|(_, handle)| handle);
            // Worded as building the invention words it.
            attach_from_handle_resolving(id, handle, &self.directory, &self.surfaces).map_err(
                |error| {
                    GraphCommandError::ModuleBuildFailed(format!(
                        "{CONTROL_SCHEDULER_TYPE_ID} '{id}': {error}"
                    ))
                },
            )?;
        }
        self.rescheduling
            .rebinds(&self.surfaces, &self.built)
            .map(drop)
    }

    /// The rest of [`Self::prepare`], once [`Self::attach`] has succeeded:
    /// prepares each new instance and compiles the next topology.
    pub(crate) fn compile(mut self) -> PreparedChange {
        if self.edits == 0 {
            // Nothing to compile or publish.
            return PreparedChange {
                base_generation: self.base_generation,
                mirror: self.mirror,
                surfaces: self.surfaces,
                built: self.built,
                ranges: Vec::new(),
                piece: None,
                rescheduling: Rescheduling::default(),
                publication: None,
                packed: Packed::default(),
                writes: Vec::new(),
                authored_at: None,
            };
        }
        // Attached, so each new instance can do its one-time setup here
        // rather than in its first block on the audio thread.
        // Writes made while building reach the instance here, while it is
        // still on this thread; the surface takes requests only once the
        // change commits (see `LiveGraph::commit_with`), and refuses writes
        // in between, or forever if the change never commits.
        let piece = self.place_piece();
        for module in self.built.values_mut() {
            if let Some(instance) = module.instance.as_mut() {
                if let Some(surface) = &module.surface {
                    surface.bind(Route::Prepared, instance.module_mut());
                }
                instance.module_mut().prepare_for_publication();
            }
        }
        // Read once: what the publication compiles with is what it holds.
        self.mirror.targets = self.targets_now();
        self.keep_orders_inaudible();
        self.mirror.settle_timelines();
        let ramp_room = self.grow_ramp_room();
        let ranges = self.renarrowed();
        let mut publication =
            build_publication(&self.mirror, piece, &mut self.built, self.block_size);
        publication.ramp_room = ramp_room;
        publication.ranges = ranges;
        PreparedChange {
            base_generation: self.base_generation,
            mirror: self.mirror,
            surfaces: self.surfaces,
            built: self.built,
            ranges: self.ranges,
            piece: self.declaring,
            rescheduling: self.rescheduling,
            publication: Some(publication),
            packed: Packed::default(),
            writes: Vec::new(),
            authored_at: None,
        }
    }
}

fn same_edge(a: &RoutingConnection, b: &RoutingConnection) -> bool {
    a.from_module == b.from_module
        && a.from_port == b.from_port
        && a.to_module == b.to_module
        && a.to_port == b.to_port
}

/// A change ready to publish: the next mirror and the compiled publication,
/// valid only on top of the publication it was prepared against.
pub(crate) struct PreparedChange {
    /// The publisher generation the change was prepared against; a newer
    /// one makes the change stale, and the publisher refuses it.
    pub(crate) base_generation: u64,
    pub(crate) mirror: TopologyMirror,
    /// The control-surface directory as the change will leave it, for
    /// validating control writes that land with it.
    pub(crate) surfaces: SurfaceMap,
    pub(crate) built: IndexMap<String, BuiltModule>,
    /// The ranges its publication changes on modules that play on.
    pub(crate) ranges: Vec<ShownControl>,
    /// What the document it adopts makes of the piece's own controls.
    pub(crate) piece: Option<PieceChange>,
    /// What surviving schedulers re-resolve for, which the commit does
    /// under the publisher.
    pub(crate) rescheduling: Rescheduling,
    /// The compiled next topology; `None` when the change edits nothing.
    pub(crate) publication: Option<Box<Publication>>,
    /// What the commit packed into the publication for surviving
    /// schedulers. Kept here, a refused change comes back with it.
    pub(super) packed: Packed,
    /// The controls its caller writes once it commits, as an edit batch or
    /// a reload does: an authored write to one, not yet recorded, is
    /// replaced (see `authored::Fence`), whatever value it writes.
    pub(crate) writes: Vec<(String, String)>,
    /// The retained document's authored epoch it was planned at, for a
    /// change that records a document planned from it (an edit batch's, a
    /// reload's), which lacks the authored writes recorded since. An
    /// untimed commit records them again on top of it, and a timed one
    /// folds them into the edit waiting; either is refused `TopologyMoved`
    /// once they are no longer all kept (see `RuntimeState::authored_log`).
    pub(crate) authored_at: Option<u64>,
}

impl PreparedChange {
    /// The modules it rebuilds taking over the instance they replace (see
    /// [`GraphChange::upsert_carried`]), in build order.
    pub(crate) fn carried(&self) -> Vec<String> {
        let carried = self.built.iter().filter(|(_, module)| module.carried);
        carried.map(|(id, _)| id.clone()).collect()
    }

    /// Whether the change edits nothing.
    pub(crate) fn is_empty(&self) -> bool {
        self.publication.is_none()
    }
}
