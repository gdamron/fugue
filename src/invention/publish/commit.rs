//! Publishing a prepared change and committing the runtime's mirrors with
//! it, under the publisher.

use indexmap::IndexMap;
use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(test)]
use super::tests;
use super::{
    authored, publisher, rebind, CancelCause, Contested, GraphChange, LiveGraph, PreparedChange,
    Publisher, Refused,
};
use crate::invention::declared::RequestPort;
use crate::invention::graph::RoutingConnection;
use crate::invention::orchestration::ModulePorts;
use crate::invention::runtime::{ControlSurfaceInstance, GraphCommandError};
use crate::invention::state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState};
use crate::ModuleRegistry;

/// The runtime's mirrors of the graph a commit updates: control surfaces,
/// module ports and the state.
pub(super) type Mirrors<'a> = (
    &'a Mutex<IndexMap<String, ControlSurfaceInstance>>,
    &'a Mutex<IndexMap<String, ModulePorts>>,
    &'a Mutex<RuntimeState>,
);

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
    /// replaced (see [`GraphChange::upsert_carried`]), in build order.
    pub(crate) carried: Vec<String>,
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
    /// Publishes a prepared change and commits the runtime mirrors together.
    /// Fails with nothing changed when another change published since
    /// [`Self::begin`] ([`GraphCommandError::TopologyMoved`]), an empty
    /// change included, or the audio thread is gone. An empty change that
    /// is still current publishes nothing.
    // Live callers retain state with the change through `commit_with`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn commit(&self, prepared: PreparedChange) -> Result<Committed, GraphCommandError> {
        self.commit_with(prepared, |_| {})
    }

    /// [`Self::commit`], then `retain` on the runtime state in the same step,
    /// before the publisher is released: whatever `retain` records (a
    /// reload's document, say) lands with the change it describes, and no
    /// other edit can commit in between. `retain` runs only when the change
    /// commits, an empty change included.
    pub(crate) fn commit_with(
        &self,
        prepared: PreparedChange,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Result<Committed, GraphCommandError> {
        self.reclaim();
        self.commit_locked(self.lock(), prepared, Some(retain))
    }

    /// [`Self::commit_with`], also adopting `registry`, when given, as the
    /// registry later edits build against, in the same step. An edit that
    /// built a module against the previous registry and has yet to commit is
    /// refused and builds it again (see [`Self::add_module`]), so no edit
    /// commits an instance of a superseded definition. Adopted only when the
    /// change commits, an empty change included.
    pub(crate) fn commit_adopting(
        &self,
        prepared: PreparedChange,
        registry: Option<Arc<ModuleRegistry>>,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Result<Committed, GraphCommandError> {
        let mut superseded = None;
        self.reclaim();
        let publisher = self.lock();
        // `retain` runs only when the change commits, under the publisher.
        let result = self.commit_locked(
            publisher,
            prepared,
            Some(|state: &mut RuntimeState| {
                superseded = registry.map(|registry| self.registry.replace(registry));
                retain(state);
            }),
        );
        // The previous registry drops off the publisher's lock.
        drop(superseded);
        result
    }

    /// Prepares and publishes one change while holding the publisher, so no
    /// other change can publish in between and it never goes stale. `edit`
    /// applies the change's edits; build modules before calling, so builds
    /// stay outside the lock.
    pub(crate) fn edit(
        &self,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        self.edit_against(None, edit)
    }

    /// [`Self::edit`] for an edit adding modules built against `built_with`:
    /// refused with [`GraphCommandError::TopologyMoved`], before `edit`
    /// runs, when a commit has adopted another registry since.
    pub(super) fn edit_against(
        &self,
        built_with: Option<&Arc<ModuleRegistry>>,
        edit: impl FnOnce(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        self.reclaim();
        let publisher = self.lock();
        if built_with.is_some_and(|registry| !self.registry.is_current(registry)) {
            drop(publisher);
            return Err(GraphCommandError::TopologyMoved);
        }
        let mut change = self.change_on(&publisher);
        if let Err(error) = edit(&mut change).and_then(|()| change.attach()) {
            // The change's instances drop off the lock.
            drop(publisher);
            drop(change);
            return Err(error);
        }
        let discarded = change.take_discarded();
        let result = self.commit_locked(publisher, change.compile(), None::<fn(&mut _)>);
        // Modules the edit displaced drop off the lock too.
        drop(discarded);
        result
    }

    /// Publishes `prepared` and commits the mirrors under `publisher`. A
    /// stale change is refused before the empty-change shortcut, so a caller
    /// never commits work planned against a topology that has moved.
    /// Whatever the change or the publication leaves to free is dropped
    /// after the guard is released.
    ///
    /// A change with `retain` records a document of its own: even empty, it
    /// cancels a timed edit waiting, whose document would replace it as it
    /// is adopted (`TopologyMoved`, nothing changed, when that edit landed
    /// meanwhile). An empty change without, such as removing a module that
    /// is not there, changes nothing and cancels nothing.
    fn commit_locked(
        &self,
        mut publisher: MutexGuard<'_, Publisher>,
        mut prepared: PreparedChange,
        retain: Option<impl FnOnce(&mut RuntimeState)>,
    ) -> Result<Committed, GraphCommandError> {
        if prepared.base_generation != publisher.generation() {
            drop(publisher);
            drop(prepared);
            return Err(GraphCommandError::TopologyMoved);
        }
        // The authored writes recorded since the change was planned (taken
        // just now, as the publisher was locked, or before), which its
        // document lacks: recorded again on top of it.
        let Some(since) = authored::Since::of(&prepared, &self.state) else {
            drop(publisher);
            drop(prepared);
            return Err(GraphCommandError::TopologyMoved);
        };
        let writes = std::mem::take(&mut prepared.writes);
        // Every commit counts, even one that publishes nothing (a reload or
        // an edit batch that only writes controls): conservative. Under the
        // publisher, as a write records itself (publisher, then the log).
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .edited();
        if prepared.is_empty() {
            let Some(retain) = retain else {
                drop(publisher);
                return Ok(Committed::default());
            };
            if !publisher.cancel_timed(|| CancelCause::Commit) {
                drop(publisher);
                drop(prepared);
                return Err(GraphCommandError::TopologyMoved);
            }
            let fence = authored::Fence::open(&self.pending, &self.state, (&VecDeque::new(), None));
            retain(&mut self.state.lock().unwrap());
            since.rebase(&self.state, (&[], &writes));
            fence.close(
                (&self.pending, &self.state),
                (&[], &writes),
                (&mut VecDeque::new(), None),
            );
            let contested = self.contested(&[], &writes);
            drop(publisher);
            #[cfg(test)]
            tests::after_commit();
            return Ok(Committed {
                contested,
                ..Committed::default()
            });
        }
        // Once the audio side is gone, `publish` refuses with
        // `AudioThreadStopped` rather than a `QueueFull` to retry forever.
        if !self.reclaimer.threaded() && publisher.audio_alive() && self.backlogged(&publisher) {
            drop(publisher);
            drop(prepared);
            return Err(GraphCommandError::QueueFull);
        }
        // Under the publisher, where a schedule write records itself, so
        // each survivor re-resolves the schedule it will be playing.
        let written = match rebind::pack(&mut prepared) {
            Ok(packed) => packed.written,
            Err(error) => {
                drop(publisher);
                drop(prepared);
                return Err(error);
            }
        };
        let published = match publisher.publish(prepared) {
            Ok(published) => published,
            Err(Refused { error, change }) => {
                drop(publisher);
                drop(change);
                return Err(error);
            }
        };
        for schedule in written {
            schedule.record();
        }
        let retain = |state: &mut RuntimeState| {
            if let Some(retain) = retain {
                retain(state);
            }
        };
        // Authored writes not yet recorded that the change replaced are
        // forgotten (see `authored::Fence`).
        let fence = authored::Fence::open(&self.pending, &self.state, (&VecDeque::new(), None));
        let mut committed = self.commit_published(&publisher, published, &self.port(), retain);
        let discarded = committed.discarded();
        since.rebase(&self.state, (&discarded, &writes));
        fence.close(
            (&self.pending, &self.state),
            (&discarded, &writes),
            (&mut VecDeque::new(), None),
        );
        committed.contested = self.contested(&discarded, &writes);
        drop(publisher);
        #[cfg(test)]
        tests::after_commit();
        self.settle();
        Ok(committed)
    }

    /// Commits the runtime mirrors to `published`, now the publisher's
    /// mirror, under `publisher`, built modules' surfaces submitting
    /// through `port`, then runs `retain` on the state.
    fn commit_published(
        &self,
        publisher: &Publisher,
        published: publisher::Published,
        port: &RequestPort,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Committed {
        let mirrors = (&*self.control_surfaces, &*self.module_ports, &*self.state);
        Self::commit_mirrors(mirrors, publisher, published, port, retain)
    }

    /// [`Self::commit_published`], on the mirrors given.
    pub(super) fn commit_mirrors(
        (control_surfaces, module_ports, state): Mirrors<'_>,
        publisher: &Publisher,
        published: publisher::Published,
        port: &RequestPort,
        retain: impl FnOnce(&mut RuntimeState),
    ) -> Committed {
        let mirror = publisher.mirror();
        let removed: Vec<&String> = published
            .previous
            .modules
            .keys()
            .filter(|id| !mirror.modules.contains_key(*id))
            .collect();

        {
            // Retired under the publisher, so a write racing this commit
            // never reaches the module that replaces one (see
            // `invention::declared`).
            let mut surfaces = control_surfaces.lock().unwrap();
            for id in &removed {
                if let Some(surface) = surfaces.shift_remove(*id) {
                    surface.retire();
                }
            }
            for id in published.built.keys() {
                if let Some(surface) = surfaces.get(id) {
                    surface.retire();
                }
            }
            // Published now, so each built module's writes are requests
            // resolved against this generation, where it is the module.
            for (id, module) in &published.built {
                match &module.surface {
                    Some(surface) => {
                        surface.activate(port.to(id));
                        surfaces.insert(id.clone(), surface.clone());
                    }
                    None => {
                        surfaces.shift_remove(id);
                    }
                }
            }
        }
        *module_ports.lock().unwrap() = mirror
            .modules
            .iter()
            .map(|(id, module)| (id.clone(), module.ports.clone()))
            .collect();
        {
            let mut state = state.lock().unwrap();
            for id in &removed {
                state.modules.shift_remove(*id);
                state.written_since.forget(id);
                state.performed.forget(id);
                state.document_remove_module(id);
            }
            for (id, module) in &published.built {
                // A carried instance plays on with what was written to it.
                if module.carried {
                    state.carry_module(id, &module.info, false);
                    continue;
                }
                state.modules.insert(id.clone(), module.info.clone());
                state.written_since.forget(id);
                state.performed.forget(id);
                state.document_upsert_module(id, &module.info, module.surface.as_ref());
            }
            state.connections = mirror.edges.iter().map(connection_info).collect();
            retain(&mut state);
        }

        let mut committed = Committed {
            stopped: removed.into_iter().cloned().collect(),
            ..Committed::default()
        };
        for (id, module) in published.built {
            if published.previous.modules.contains_key(&id) {
                committed.stopped.push(id.clone());
            }
            if module.carried {
                committed.carried.push(id.clone());
            }
            for (name, handle) in module.handles {
                committed.handles.insert(format!("{id}.{name}"), handle);
            }
            committed.started.push(module.info);
        }
        committed
    }
}

/// An edge in the runtime's connection form.
pub(super) fn connection_info(edge: &RoutingConnection) -> RuntimeConnectionInfo {
    RuntimeConnectionInfo {
        from: edge.from_module.clone(),
        from_port: edge.from_port.clone(),
        to: edge.to_module.clone(),
        to_port: edge.to_port.clone(),
    }
}
