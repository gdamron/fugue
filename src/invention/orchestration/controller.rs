//! Structural edits to a running graph, live or offline.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use super::{ModulePorts, RuntimeSnapshot};
use crate::invention::graph::SignalGraph;
use crate::invention::publish::{edge, edit_offline, Committed, GraphChange, LiveGraph, Mirrors};
use crate::invention::runtime::GraphCommandError;
use crate::registry::ModuleRegistry;

/// Cloneable mutation handle used by orchestration hosts and external APIs.
///
/// Live runtimes publish structural changes through the runtime's single
/// publisher (see `crate::invention::publish`), while render runtimes apply
/// the same edits directly to the in-memory graph.
#[derive(Clone)]
pub struct RuntimeController {
    pub(crate) snapshot: RuntimeSnapshot,
    pub(crate) sample_rate: u32,
    pub(crate) edited: EditedGraph,
}

/// The graph a controller edits.
#[derive(Clone)]
pub(crate) enum EditedGraph {
    /// Builds against the live graph's current registry, so a controller
    /// that outlives a reload builds what the reload adopted.
    Live(LiveGraph),
    Offline(OfflineGraph),
}

/// An offline render's graph, and what an edit of it reads and mirrors.
#[derive(Clone)]
pub(crate) struct OfflineGraph {
    pub(crate) graph: Arc<Mutex<SignalGraph>>,
    pub(crate) registry: Arc<ModuleRegistry>,
    pub(crate) module_ports: Arc<Mutex<IndexMap<String, ModulePorts>>>,
}

impl RuntimeController {
    /// Applies `edit` to an offline render's graph as one change, as a live
    /// edit would (see [`edit_offline`]).
    fn edit_offline(
        &self,
        offline: &OfflineGraph,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        // The authored timed writes the render applied are recorded before
        // the edit rewrites the document, as the daemon recorded them.
        self.snapshot.settle_offline_authored();
        let mirrors = Mirrors {
            surfaces: &self.snapshot.control_surfaces,
            ports: &offline.module_ports,
            state: &self.snapshot.state,
        };
        let settle = || self.snapshot.settle_offline_authored();
        edit_offline(&offline.graph, mirrors, (false, &settle), edit)
    }

    /// Builds and inserts a module into the current graph, replacing one
    /// with the same id in place; connections to ports the new module lacks
    /// are dropped.
    ///
    /// Returned handles are flattened as `<module_id>.<handle_name>` to match
    /// the runtime's existing handle naming scheme.
    pub fn add_module(
        &self,
        module_id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<HashMap<String, Arc<dyn Any + Send + Sync>>, GraphCommandError> {
        let committed = match &self.edited {
            EditedGraph::Live(live) => {
                live.add_module(self.sample_rate, module_id, module_type, config)
            }
            EditedGraph::Offline(offline) => {
                let registry = &offline.registry;
                let ranges =
                    (self.snapshot.state.lock().unwrap()).ranges_of(module_id, module_type);
                let spec = (module_id, module_type, config);
                let built = GraphChange::build_within(registry, self.sample_rate, spec, &ranges)?;
                self.edit_offline(offline, |change| {
                    change.upsert(module_id, built);
                    Ok(())
                })
            }
        }?;
        Ok(committed.handles)
    }

    /// Removes a module and any connections that reference it. Refused,
    /// with nothing changed, while a schedule still targets it.
    pub fn remove_module(&self, module_id: &str) -> Result<(), GraphCommandError> {
        match &self.edited {
            EditedGraph::Live(live) => live.remove_module(module_id).map(drop),
            EditedGraph::Offline(offline) => self
                .edit_offline(offline, |change| {
                    change.remove(module_id);
                    Ok(())
                })
                .map(drop),
        }
    }

    /// Connects an output port to an input port after validating both ends;
    /// refused when they are connected already.
    pub fn connect(
        &self,
        from_module: &str,
        from_port: &str,
        to_module: &str,
        to_port: &str,
    ) -> Result<(), GraphCommandError> {
        let edge = edge(from_module, from_port, to_module, to_port);
        match &self.edited {
            EditedGraph::Live(live) => live.connect(edge),
            EditedGraph::Offline(offline) => self
                .edit_offline(offline, |change| change.connect(edge))
                .map(drop),
        }
    }

    /// Removes a connection between two ports if present.
    pub fn disconnect(
        &self,
        from_module: &str,
        from_port: &str,
        to_module: &str,
        to_port: &str,
    ) -> Result<(), GraphCommandError> {
        let edge = edge(from_module, from_port, to_module, to_port);
        match &self.edited {
            EditedGraph::Live(live) => live.disconnect(edge),
            EditedGraph::Offline(offline) => self
                .edit_offline(offline, |change| {
                    change.disconnect(edge);
                    Ok(())
                })
                .map(drop),
        }
    }
}
