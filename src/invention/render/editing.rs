//! Graph edits on an offline render, made through the same change a live
//! edit makes and applied to the owned graph in place (see
//! [`edit_offline`]).

use std::sync::{Arc, Mutex};

use super::RenderEngine;
use crate::invention::graph::SignalGraph;
use crate::invention::publish::{edge, edit_offline, Committed, GraphChange, Mirrors};
use crate::invention::runtime::GraphCommandError;
use crate::InventionHandles;

impl RenderEngine {
    /// Adds a module, replacing one with the same id in place; connections
    /// to ports the new module lacks are dropped, and surviving schedulers
    /// that target it re-resolve against the new instance, as on a live
    /// graph.
    pub fn add_module(
        &self,
        module_id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<(), GraphCommandError> {
        let graph = self.loaded()?;
        let ranges = (self.state.lock().unwrap()).ranges_of(module_id, module_type);
        let spec = (module_id, module_type, config);
        let built = GraphChange::build_within(&self.registry, self.sample_rate, spec, &ranges)?;
        let committed = self.edit(graph, |change| {
            change.upsert(module_id, built);
            Ok(())
        })?;
        self.follow_up(committed);
        Ok(())
    }

    /// Removes a module and its connections; a missing module is a no-op.
    /// Refused, with nothing changed, while a schedule still targets it.
    pub fn remove_module(&self, module_id: &str) -> Result<(), GraphCommandError> {
        let graph = self.loaded()?;
        let committed = self.edit(graph, |change| {
            change.remove(module_id);
            Ok(())
        })?;
        self.follow_up(committed);
        Ok(())
    }

    /// Connects an output port to an input port. Refused, with nothing
    /// changed, when either module or port does not exist or the two are
    /// connected already.
    pub fn connect(
        &self,
        from_module: &str,
        from_port: &str,
        to_module: &str,
        to_port: &str,
    ) -> Result<(), GraphCommandError> {
        let graph = self.loaded()?;
        let edge = edge(from_module, from_port, to_module, to_port);
        self.edit(graph, |change| change.connect(edge)).map(drop)
    }

    /// Removes a connection; a missing one is a no-op.
    pub fn disconnect(
        &self,
        from_module: &str,
        from_port: &str,
        to_module: &str,
        to_port: &str,
    ) -> Result<(), GraphCommandError> {
        let graph = self.loaded()?;
        let edge = edge(from_module, from_port, to_module, to_port);
        self.edit(graph, |change| {
            change.disconnect(edge);
            Ok(())
        })
        .map(drop)
    }

    pub(super) fn loaded(&self) -> Result<&Arc<Mutex<SignalGraph>>, GraphCommandError> {
        self.graph
            .as_ref()
            .ok_or_else(|| GraphCommandError::ControlError("no invention loaded".to_string()))
    }

    /// [`Self::edit_landing`] of an edit made now: the authored timed
    /// writes the last renders applied are recorded first, before the
    /// edit rewrites the document, as the daemon recorded them. Control
    /// thread: a timed edit landing in a render is not made here.
    pub(super) fn edit(
        &self,
        graph: &Arc<Mutex<SignalGraph>>,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        self.settle_timed_writes();
        self.edit_landing(graph, false, edit)
    }

    /// [`Self::edit`], installed as a timed edit lands when `landing` (see
    /// `SignalGraph::install_offline`).
    pub(super) fn edit_landing(
        &self,
        graph: &Arc<Mutex<SignalGraph>>,
        landing: bool,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        let settle = || self.settle_timed_writes();
        edit_offline(graph, self.mirrors(), (landing, &settle), edit)
    }

    /// What an edit commits to with the graph.
    pub(super) fn mirrors(&self) -> Mirrors<'_> {
        Mirrors {
            surfaces: &self.control_surfaces,
            ports: &self.module_ports,
            state: &self.state,
        }
    }

    /// Stops the scripts, agents and handles of removed or replaced modules
    /// and starts those of newly built ones, as a live edit does.
    pub(super) fn follow_up(&self, committed: Committed) {
        let mut handles = self.handles.lock().unwrap();
        for id in &committed.stopped {
            self.scripts.stop_module(id);
            self.agents.stop_module(id);
            handles.remove_prefix(&format!("{id}."));
        }
        handles.merge(InventionHandles::new(committed.handles));
        drop(handles);
        for info in committed.started {
            match info.module_type.as_str() {
                "code" => self.scripts.start_module(
                    self.controller().expect("render controller available"),
                    info,
                ),
                "agent" => self.agents.start_module(
                    self.controller().expect("render controller available"),
                    info,
                ),
                _ => {}
            }
        }
    }
}
