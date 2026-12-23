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
    /// The registry an offline render builds modules against: `Some` exactly
    /// when `graph` is. A live controller has none of its own; it builds
    /// through `live`, against the live graph's current registry.
    pub(crate) registry: Option<ModuleRegistry>,
    pub(crate) sample_rate: u32,
    pub(crate) graph: Option<Arc<Mutex<SignalGraph>>>,
    pub(crate) live: Option<LiveGraph>,
    pub(crate) module_ports: Arc<Mutex<IndexMap<String, ModulePorts>>>,
}

impl RuntimeController {
    /// Applies `edit` to an offline render's graph as one change, as a live
    /// edit would (see [`edit_offline`]).
    fn edit_offline(
        &self,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        let graph = self
            .graph
            .as_ref()
            .ok_or(GraphCommandError::AudioThreadStopped)?;
        // The authored timed writes the render applied are recorded before
        // the edit rewrites the document, as the daemon recorded them.
        self.snapshot.settle_offline_authored();
        let mirrors = Mirrors {
            surfaces: &self.snapshot.control_surfaces,
            ports: &self.module_ports,
            state: &self.snapshot.state,
        };
        let settle = || self.snapshot.settle_offline_authored();
        edit_offline(graph, mirrors, (false, &settle), edit)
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
        if let Some(live) = &self.live {
            // Built against the live graph's current registry, not this
            // controller's (see `RunningInvention::controller`).
            return live
                .add_module(self.sample_rate, module_id, module_type, config)
                .map(|committed| committed.handles);
        }
        let built = GraphChange::build(
            self.registry
                .as_ref()
                .expect("a render controller carries its registry"),
            self.sample_rate,
            module_id,
            module_type,
            config,
        )?;
        self.edit_offline(|change| {
            change.upsert(module_id, built);
            Ok(())
        })
        .map(|committed| committed.handles)
    }

    /// Removes a module and any connections that reference it. Refused,
    /// with nothing changed, while a schedule still targets it.
    pub fn remove_module(&self, module_id: &str) -> Result<(), GraphCommandError> {
        if let Some(live) = &self.live {
            return live.remove_module(module_id).map(drop);
        }
        self.edit_offline(|change| {
            change.remove(module_id);
            Ok(())
        })
        .map(drop)
    }

    /// Connects an output port to an input port after validating both ends.
    pub fn connect(
        &self,
        from_module: &str,
        from_port: &str,
        to_module: &str,
        to_port: &str,
    ) -> Result<(), GraphCommandError> {
        let edge = edge(from_module, from_port, to_module, to_port);
        if let Some(live) = &self.live {
            return live.connect(edge);
        }
        self.edit_offline(|change| change.connect(edge)).map(drop)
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
        if let Some(live) = &self.live {
            return live.disconnect(edge);
        }
        self.edit_offline(|change| {
            change.disconnect(edge);
            Ok(())
        })
        .map(drop)
    }
}
