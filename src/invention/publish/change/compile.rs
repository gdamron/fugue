//! Compiling a change's mirror into the publication that installs it.

use indexmap::IndexMap;

use super::{order, BuiltModule, TopologyMirror};
use crate::invention::graph::{
    compile_topology, vacant, Arrival, Origin, Publication, SurvivorRemap, TopologyFacts,
};
use crate::FeedbackCut;

/// Compilation facts read from a mirror, with each module's control
/// targets read from its surface beforehand (see [`order::Targets`]).
pub(super) struct MirrorFacts<'a> {
    pub(super) mirror: &'a TopologyMirror,
    pub(super) targets: &'a order::Targets,
}

impl TopologyFacts for MirrorFacts<'_> {
    fn module_count(&self) -> usize {
        self.mirror.modules.len()
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.mirror.modules.get_index_of(id)
    }

    fn input_index(&self, module: usize, port: &str) -> Option<usize> {
        let (_, m) = self.mirror.modules.get_index(module)?;
        m.ports.inputs.iter().position(|p| p == port)
    }

    fn output_index(&self, module: usize, port: &str) -> Option<usize> {
        let (_, m) = self.mirror.modules.get_index(module)?;
        m.ports.outputs.iter().position(|p| p == port)
    }

    fn output_count(&self, module: usize) -> usize {
        self.mirror
            .modules
            .get_index(module)
            .map(|(_, m)| m.ports.outputs.len())
            .unwrap_or(0)
    }

    fn control_targets(&self, module: usize) -> Vec<String> {
        let Some((id, _)) = self.mirror.modules.get_index(module) else {
            return Vec::new();
        };
        let mut targets = self.targets.get(id).cloned().unwrap_or_default();
        let watched = self
            .mirror
            .watches
            .iter()
            .filter(|(source, _)| source == id);
        targets.extend(watched.map(|(_, target)| target.clone()));
        targets
    }

    fn feedback_cut(&self, module: usize) -> Option<FeedbackCut> {
        self.mirror.modules.get_index(module)?.1.cut
    }

    fn is_held(&self, module: usize, port: usize) -> bool {
        let mirrored = self.mirror.modules.get_index(module);
        mirrored.is_some_and(|(_, m)| m.held.get(port) == Some(&true))
    }
}

/// Compiles `mirror` into a publication, taking each module's prepared
/// instance out of `built` and a survivor placeholder otherwise.
pub(super) fn build_publication(
    mirror: &TopologyMirror,
    built: &mut IndexMap<String, BuiltModule>,
    block_size: usize,
) -> Box<Publication> {
    let n = mirror.modules.len();
    let mut modules = IndexMap::with_capacity(n);
    let mut arrivals = Vec::with_capacity(n);
    for id in mirror.modules.keys() {
        let prepared = built
            .get_mut(id)
            .and_then(|module| Some((module.instance.take()?, module.origin())));
        let (instance, origin) = prepared.unwrap_or_else(|| (vacant(), Origin::Survivor));
        modules.insert(id.clone(), instance);
        arrivals.push(Arrival::new(origin));
    }
    let sinks = mirror.sinks();
    let topology = compile_topology(
        &MirrorFacts {
            mirror,
            targets: &mirror.targets,
        },
        &mirror.edges,
        &sinks,
        block_size,
        crate::invention::graph::feedback_chunks(),
    );
    Box::new(Publication {
        modules,
        arrivals,
        sinks,
        edges: mirror.edges.clone(),
        topology,
        remap: SurvivorRemap::default(),
        generation: 0,
        handovers: Vec::new(),
        ranges: Vec::new(),
        fate: None,
        ramp_room: None,
        note_taps: None,
        tap_keys: None,
    })
}
