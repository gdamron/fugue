//! The runtime's mirrors of a graph, and committing an installed change to
//! them: one path for a live graph and an offline render.

use indexmap::IndexMap;
use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::publisher::Published;
use super::{Contested, LiveGraph, TopologyMirror};
use crate::invention::declared::Route;
use crate::invention::graph::RoutingConnection;
use crate::invention::orchestration::ModulePorts;
use crate::invention::state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState};
use crate::modules::control_scheduler::SurfaceDirectory;

/// The runtime's mirrors of the graph a commit updates.
#[derive(Clone, Copy)]
pub(crate) struct Mirrors<'a> {
    pub(crate) surfaces: &'a SurfaceDirectory,
    pub(crate) ports: &'a Mutex<IndexMap<String, ModulePorts>>,
    pub(crate) state: &'a Mutex<RuntimeState>,
}

/// What a committed change did, for the caller's follow-up work.
#[derive(Default)]
pub(crate) struct Committed {
    /// Handles of the modules the change built, keyed `<module_id>.<name>`.
    pub(crate) handles: HashMap<String, Arc<dyn Any + Send + Sync>>,
    /// Modules the change built (added or replaced), in build order.
    pub(crate) started: Vec<RuntimeModuleInfo>,
    /// Modules the change removed or replaced.
    pub(crate) stopped: Vec<String>,
    /// Modules the change replaced with an instance taking over the one it
    /// replaced (see `GraphChange::upsert_carried`), in build order.
    pub(crate) carried: Vec<String>,
    /// What building its modules set aside, each naming the module (see
    /// `BuiltModule::warnings`).
    pub(crate) warnings: Vec<String>,
    /// Its caller's writes to modules it kept that a timed authored write
    /// contests, recorded as they apply (see [`Contested`]).
    pub(crate) contested: Contested,
}

impl Committed {
    /// The modules whose controls went with the instance it stopped: those
    /// removed or replaced, but not those taking over the instance they
    /// replace, whose controls play on (and whose waiting writes apply).
    pub(crate) fn discarded(&self) -> Vec<String> {
        let carried = |id: &&String| self.carried.contains(id);
        self.stopped
            .iter()
            .filter(|id| !carried(id))
            .cloned()
            .collect()
    }
}

impl LiveGraph {
    /// The mirrors this graph's commits update.
    pub(super) fn mirrors(&self) -> Mirrors<'_> {
        Mirrors {
            surfaces: &self.control_surfaces,
            ports: &self.module_ports,
            state: &self.state,
        }
    }
}

impl Mirrors<'_> {
    /// Updates the mirrors to `mirror`, the topology `published` leaves,
    /// then runs `retain` on the state, in the same step. Call it holding
    /// what serializes changes to the graph: the publisher of a live one,
    /// the lock of an offline render's.
    ///
    /// Surfaces of removed and replaced modules retire, and those of the
    /// modules built submit through `route` from here on. The retained
    /// document follows the change too, unless `adopting`: `retain` then
    /// replaces it.
    pub(super) fn commit(
        self,
        mirror: &TopologyMirror,
        Published {
            previous, built, ..
        }: Published,
        route: impl Fn(&str) -> Route,
        adopting: bool,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Committed {
        let mut removed: Vec<String> = previous
            .iter()
            .filter(|id| !mirror.modules.contains_key(*id))
            .cloned()
            .collect();
        {
            // Retired before the graph's lock is released, so a write
            // racing this commit never reaches the module that replaces one
            // (see `invention::declared`).
            let mut surfaces = self.surfaces.lock().unwrap();
            for id in &removed {
                if let Some(surface) = surfaces.shift_remove(id) {
                    surface.retire();
                }
            }
            for id in built.keys() {
                if let Some(surface) = surfaces.get(id) {
                    surface.retire();
                }
            }
            // Installed or published already, so each built module's writes
            // resolve against the topology where it is the module.
            for (id, module) in &built {
                match &module.surface {
                    Some(surface) => {
                        surface.activate(route(id));
                        surfaces.insert(id.clone(), surface.clone());
                    }
                    None => {
                        surfaces.shift_remove(id);
                    }
                }
            }
        }
        *self.ports.lock().unwrap() = mirror
            .modules
            .iter()
            .filter(|(_, module)| module.piece.is_none())
            .map(|(id, module)| (id.clone(), module.ports.clone()))
            .collect();
        {
            let mut state = self.state.lock().unwrap();
            // Where the piece's own controls play was never a module of it.
            removed.retain(|id| {
                let listed = state.modules.contains_key(id);
                if !listed {
                    state.performed.forget(id);
                }
                listed
            });
            for id in &removed {
                state.modules.shift_remove(id);
                state.written_since.forget(id);
                state.performed.forget(id);
                if !adopting {
                    state.document_remove_module(id);
                }
            }
            for (id, module) in &built {
                if module.module.piece.is_some() {
                    // Unless one had its id, and is gone with it.
                    if state.modules.shift_remove(id).is_some() {
                        state.written_since.forget(id);
                        state.performed.forget(id);
                        removed.push(id.clone());
                    }
                    continue;
                }
                // A carried instance plays on with what was written to it.
                if module.carried {
                    state.carry_module(id, &module.info, adopting);
                    continue;
                }
                state.modules.insert(id.clone(), module.info.clone());
                state.written_since.forget(id);
                state.performed.forget(id);
                if !adopting {
                    state.document_upsert_module(id, &module.info, module.surface.as_ref());
                }
            }
            state.connections = mirror.edges.iter().map(connection_info).collect();
            retain(&mut state);
        }

        let mut committed = Committed {
            stopped: removed,
            ..Committed::default()
        };
        for (id, module) in built {
            if module.module.piece.is_some() {
                continue;
            }
            if previous.contains(&id) {
                committed.stopped.push(id.clone());
            }
            if module.carried {
                committed.carried.push(id.clone());
            }
            committed.warnings.extend(module.warnings);
            for (name, handle) in module.handles {
                committed.handles.insert(format!("{id}.{name}"), handle);
            }
            committed.started.push(module.info);
        }
        committed
    }
}

/// An edge in the runtime's connection form.
fn connection_info(edge: &RoutingConnection) -> RuntimeConnectionInfo {
    RuntimeConnectionInfo {
        from: edge.from_module.clone(),
        from_port: edge.from_port.clone(),
        to: edge.to_module.clone(),
        to_port: edge.to_port.clone(),
    }
}
