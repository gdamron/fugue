//! Publishing a prepared change and committing the runtime's mirrors with
//! it, under the publisher.

use std::collections::VecDeque;
use std::sync::{Arc, MutexGuard};

#[cfg(test)]
use super::tests;
use super::{
    authored, rebind, CancelCause, Committed, GraphChange, LiveGraph, PendingLog, PreparedChange,
    Publisher, Refused,
};
use crate::invention::runtime::GraphCommandError;
use crate::invention::state::RuntimeState;
use crate::ModuleRegistry;

impl LiveGraph {
    /// [`Self::commit_with`], retaining nothing.
    #[cfg(test)]
    pub(crate) fn commit(&self, prepared: PreparedChange) -> Result<Committed, GraphCommandError> {
        self.commit_with(prepared, |_| {})
    }

    /// Publishes a prepared change and commits the runtime mirrors together.
    /// Fails with nothing changed when another change published since
    /// [`Self::begin`] ([`GraphCommandError::TopologyMoved`]), an empty
    /// change included, or the audio thread is gone. An empty change that
    /// is still current publishes nothing.
    ///
    /// Then runs `retain` on the runtime state in the same step, before the
    /// publisher is released: whatever `retain` records (a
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
        PendingLog::lock(&self.pending).edited();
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
        if self.reclaimer.backlogged(&publisher) {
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
        let port = self.port();
        let route = |id: &str| port.to(id);
        let mut committed =
            (self.mirrors()).commit(publisher.mirror(), published, route, false, retain);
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
}
