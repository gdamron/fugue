//! A development built from a definition a test writes out, and a module
//! running alone in an offline graph.

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use crate::invention::declared::add_offline;
use crate::invention::development::DevelopmentFactory;
use crate::invention::graph::{MasterObservers, SignalGraph};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::{GraphModule, ModuleFactory, ModuleRegistry};

/// The id [`alone`] gives the module it runs.
pub(crate) const ALONE: &str = "alone";

/// A factory of the development `definition` describes, its modules built
/// from `registry`.
pub(crate) fn factory(
    name: &str,
    definition: serde_json::Value,
    registry: ModuleRegistry,
) -> DevelopmentFactory {
    DevelopmentFactory {
        name: name.to_string(),
        definition: serde_json::from_value(definition).unwrap(),
        registry,
        registered: Default::default(),
        loaded: Default::default(),
        held_starts: Default::default(),
        probed: Default::default(),
        config_keys: Default::default(),
    }
}

/// The development `factory` builds with `config`, running [`alone`].
pub(crate) fn running(
    factory: DevelopmentFactory,
    config: serde_json::Value,
) -> (Arc<Mutex<SignalGraph>>, ControlSurfaceInstance) {
    let built = factory.build(48_000, &config).unwrap();
    let surface = built.control_surface.unwrap();
    (alone(built.module, surface.clone()), surface)
}

/// An offline graph running `module` and nothing else, as [`ALONE`].
pub(crate) fn alone(
    module: GraphModule,
    surface: ControlSurfaceInstance,
) -> Arc<Mutex<SignalGraph>> {
    let graph = Arc::new(Mutex::new(SignalGraph::new(
        IndexMap::new(),
        Vec::new(),
        Vec::new(),
        MasterObservers::default(),
    )));
    let surfaces = Mutex::new(IndexMap::new());
    add_offline(&graph, &surfaces, ALONE, module, Some(surface)).unwrap();
    graph
}
