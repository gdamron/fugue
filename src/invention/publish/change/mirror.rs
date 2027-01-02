//! The control thread's mirror of a live graph's topology.

use indexmap::IndexMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use super::{order, BuiltModule};
use crate::invention::graph::RoutingConnection;
use crate::invention::orchestration::ModulePorts;
use crate::invention::piece_controls::PieceDeclared;
use crate::invention::publish::timed_status::Touched;
use crate::invention::runtime::{GraphCommandError, ModuleInstance};
use crate::invention::timelines::{Context, Flow};
use crate::{FeedbackCut, GraphModule};

/// The publisher's view of one module: the facts topology compilation needs.
#[derive(Clone, Debug)]
pub(crate) struct MirrorModule {
    pub(crate) ports: ModulePorts,
    pub(crate) is_sink: bool,
    pub(crate) flow: Flow,
    /// The minimum delay the module declares (see
    /// [`crate::Module::feedback_cut`]): fixed for an instance, as a
    /// change to it rebuilds the module.
    pub(crate) cut: Option<FeedbackCut>,
    /// Whether each output plays a value kept between samples (see
    /// [`crate::Module::held_output`]).
    pub(crate) held: Vec<bool>,
    /// Whether beats are counted on it (see [`crate::Module::timeline`]).
    pub(crate) is_clock: bool,
    /// Numbers the module instance it mirrors: each build gets a fresh
    /// number, which a module keeps while it survives edits, so a module
    /// removed or rebuilt is told from the one now under its id (see
    /// `graph::taps`).
    pub(crate) instance: u32,
    /// What the piece declares of its own controls, when the module is
    /// where they play (see `invention::piece_controls`).
    pub(crate) piece: Option<Arc<PieceDeclared>>,
}

impl MirrorModule {
    /// The facts of `instance`, just built or about to go live, under a
    /// fresh instance number.
    pub(crate) fn of(instance: &ModuleInstance) -> Self {
        let ports = ports_of(instance);
        let held = |port| instance.module().held_output(port).is_some();
        MirrorModule {
            held: (0..ports.outputs.len()).map(held).collect(),
            ports,
            is_sink: matches!(instance, GraphModule::Sink(_)),
            flow: Flow::of(instance.module()),
            cut: instance.module().feedback_cut(),
            is_clock: instance.module().timeline().is_some(),
            instance: next_instance(),
            piece: (instance.module().piece_controls()).map(|piece| piece.declared().clone()),
        }
    }
}

/// A module instance number no other instance has had in this process.
fn next_instance() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The authoritative control-thread mirror of a live graph's topology, in
/// the audio graph's exact module order.
#[derive(Clone, Debug, Default)]
pub(crate) struct TopologyMirror {
    pub(crate) modules: IndexMap<String, MirrorModule>,
    pub(crate) edges: Vec<RoutingConnection>,
    /// Each module's timeline context, in module order, as of the latest
    /// compile (see [`Self::settle_timelines`]).
    pub(crate) timelines: Vec<Context>,
    /// Ordering-only edges, source then target by id, that requests timed
    /// by a condition watch through: the source computes before the target
    /// so the request applies on its exact sample (see `graph::conditions`).
    /// Neither routed nor saved; dropped by the first change made once no
    /// condition waits (see `GraphChange::forget_orders`).
    pub(crate) watches: Vec<(String, String)>,
    /// Each module's control targets as the topology last published was
    /// compiled with them (see `change::order`).
    pub(crate) targets: order::Targets,
    /// The room for tables' ramps the drain holds once the topology last
    /// published installs (see `change::ramp_room`); 0 for the least.
    pub(crate) table_ramps: usize,
}

impl TopologyMirror {
    /// What an edit leaving this topology, with the modules it `built`,
    /// does to module `id`, now running, as a write to its control `key`
    /// meets it: `None` when it keeps it, or rebuilds it taking over the
    /// running instance, which plays on with what is written to it
    /// meanwhile. A payload written to an instance taken over (a sample its
    /// voices play) meets the voices the edit adds built with the one
    /// before, so that counts as rebuilt.
    pub(in crate::invention::publish) fn touched(
        &self,
        built: &IndexMap<String, BuiltModule>,
        (id, key): (&str, &str),
    ) -> Option<Touched> {
        if !self.modules.contains_key(id) {
            return Some(Touched::Removed);
        }
        let module = built.get(id)?;
        let replaces = !module.carried || payload_to_carried(built, (id, key));
        replaces.then_some(Touched::Rebuilt)
    }

    /// The piece's own controls, when module `id` is where they play.
    pub(in crate::invention::publish) fn own_controls(&self, id: &str) -> Option<&PieceDeclared> {
        self.modules.get(id)?.piece.as_deref()
    }

    /// Mirrors the modules and edges of a graph about to go live.
    pub(crate) fn of(
        modules: &IndexMap<String, ModuleInstance>,
        edges: &[RoutingConnection],
    ) -> Self {
        let targets = modules
            .iter()
            .map(|(id, instance)| (id.clone(), instance.module().control_targets()));
        let targets = targets.collect();
        let modules = modules
            .iter()
            .map(|(id, instance)| (id.clone(), MirrorModule::of(instance)))
            .collect();
        let mut mirror = Self {
            modules,
            edges: edges.to_vec(),
            timelines: Vec::new(),
            watches: Vec::new(),
            targets,
            table_ramps: 0,
        };
        mirror.settle_timelines();
        mirror
    }

    /// Sink module ids, in module order.
    pub(crate) fn sinks(&self) -> Vec<String> {
        self.modules
            .iter()
            .filter(|(_, module)| module.is_sink)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Adds a module, or replaces one in place, dropping edges that touch it
    /// through ports the new module does not have.
    pub(super) fn upsert(&mut self, id: &str, module: MirrorModule) {
        let ports = &module.ports;
        self.edges.retain(|edge| kept_by_swap(id, ports, edge));
        self.modules.insert(id.to_string(), module);
    }

    /// Removes a module and every edge touching it.
    pub(super) fn remove(&mut self, id: &str) {
        self.modules.shift_remove(id);
        self.edges
            .retain(|edge| edge.from_module != id && edge.to_module != id);
    }

    /// Checks that both ends of `edge` exist with the named ports.
    pub(super) fn check_edge(&self, edge: &RoutingConnection) -> Result<(), GraphCommandError> {
        let source = self
            .modules
            .get(&edge.from_module)
            .ok_or_else(|| GraphCommandError::UnknownModule(edge.from_module.clone()))?;
        if !source.ports.outputs.contains(&edge.from_port) {
            return Err(GraphCommandError::InvalidPort(format!(
                "module '{}' does not have output port '{}' (available: {:?})",
                edge.from_module, edge.from_port, source.ports.outputs
            )));
        }
        let dest = self
            .modules
            .get(&edge.to_module)
            .ok_or_else(|| GraphCommandError::UnknownModule(edge.to_module.clone()))?;
        if !dest.ports.inputs.contains(&edge.to_port) {
            return Err(GraphCommandError::InvalidPort(format!(
                "module '{}' does not have input port '{}' (available: {:?})",
                edge.to_module, edge.to_port, dest.ports.inputs
            )));
        }
        Ok(())
    }

    /// The instance key of each module, in module order: what a
    /// publication carries for the audio thread's output taps (see
    /// `crate::invention::graph::taps`).
    pub(crate) fn instance_keys(&self) -> Vec<u32> {
        self.modules
            .values()
            .map(|module| module.instance)
            .collect()
    }
}

/// Whether an edit that `built` these modules rebuilds module `id` taking
/// over its running instance, and `key` is a payload (a sample its voices
/// play): a write to it, timed or not, leaves the voices the edit adds on
/// the payload they were built with.
pub(in crate::invention::publish) fn payload_to_carried(
    built: &IndexMap<String, BuiltModule>,
    (id, key): (&str, &str),
) -> bool {
    built
        .get(id)
        .is_some_and(|module| module.carried && module.takes_payload(key))
}

/// Whether `edge` survives module `id` being replaced by one with `ports`:
/// unless it touches the module through a port the new one lacks. The one
/// rule a swap keeps connections by, on a live graph, an offline render and
/// an edit batch's candidate document alike.
pub(crate) fn kept_by_swap(id: &str, ports: &ModulePorts, edge: &RoutingConnection) -> bool {
    (edge.from_module != id || ports.outputs.contains(&edge.from_port))
        && (edge.to_module != id || ports.inputs.contains(&edge.to_port))
}

/// Port names of a built instance.
fn ports_of(instance: &ModuleInstance) -> ModulePorts {
    let module = instance.module();
    ModulePorts {
        inputs: module.inputs().iter().map(|p| (*p).to_string()).collect(),
        outputs: module.outputs().iter().map(|p| (*p).to_string()).collect(),
    }
}
