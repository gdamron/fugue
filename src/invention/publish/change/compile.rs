//! Compiling a change's mirror into the publication that installs it.

use indexmap::IndexMap;

use super::{order, TopologyMirror};
use crate::invention::graph::{
    compile_topology, vacant, Publication, SurvivorRemap, TopologyFacts,
};
use crate::invention::runtime::ModuleInstance;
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
}

/// Compiles `mirror` into a publication, taking the prepared instance for
/// each module from `instances` and a survivor placeholder otherwise.
pub(super) fn build_publication(
    mirror: &TopologyMirror,
    instances: &mut IndexMap<String, ModuleInstance>,
    block_size: usize,
) -> Box<Publication> {
    let n = mirror.modules.len();
    let mut modules = IndexMap::with_capacity(n);
    let mut survivor = Vec::with_capacity(n);
    for id in mirror.modules.keys() {
        match instances.shift_remove(id) {
            Some(instance) => {
                modules.insert(id.clone(), instance);
                survivor.push(false);
            }
            None => {
                modules.insert(id.clone(), vacant());
                survivor.push(true);
            }
        }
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
    let inherited = vec![false; survivor.len()];
    let carried = vec![false; survivor.len()];
    let keeps_notes = vec![false; survivor.len()];
    Box::new(Publication {
        modules,
        survivor,
        inherited,
        carried,
        keeps_notes,
        sinks,
        edges: mirror.edges.clone(),
        topology,
        remap: SurvivorRemap::default(),
        generation: 0,
        handovers: Vec::new(),
        fate: None,
        ramp_room: None,
        note_taps: None,
        tap_keys: None,
    })
}
