//! Publishing a prepared change and committing the runtime's mirrors with
//! it, under the publisher.

use std::collections::VecDeque;
use std::sync::{Arc, MutexGuard};

use super::publisher::Published;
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

    /// Publishes `prepared` and commits the mirrors under `publisher`, then
    /// releases it. A refused change, and the `retain` it never ran, drop
    /// after that.
    fn commit_locked(
        &self,
        mut publisher: MutexGuard<'_, Publisher>,
        prepared: PreparedChange,
        mut retain: Option<impl FnOnce(&mut RuntimeState)>,
    ) -> Result<Committed, GraphCommandError> {
        let (publishes, waited) = (!prepared.is_empty(), publisher.timed_waiting());
        let result = self.commit_under(&mut publisher, prepared, &mut retain);
        // The writes chained to a timed edit it cancelled are refused as the
        // graph next renders.
        let cancelled = waited && !publisher.timed_waiting();
        drop(publisher);
        let committed = result.map_err(|refused| refused.error)?;
        #[cfg(test)]
        tests::after_commit();
        if publishes || cancelled {
            self.settle();
        }
        Ok(committed)
    }

    /// Everything [`Self::commit_locked`] does under `publisher`. A stale
    /// change is refused before the empty-change shortcut, so a caller
    /// never commits work planned against a topology that has moved. A
    /// refused change comes back whole, for the caller to drop off the lock.
    ///
    /// A change with `retain` records a document of its own: even empty, it
    /// cancels a timed edit waiting, whose document would replace it as it
    /// is adopted (`TopologyMoved`, nothing changed, when that edit landed
    /// meanwhile). An empty change without, such as removing a module that
    /// is not there, changes nothing and cancels nothing.
    #[allow(clippy::result_large_err)] // as `Publisher::publish`
    fn commit_under(
        &self,
        publisher: &mut Publisher,
        mut prepared: PreparedChange,
        retain: &mut Option<impl FnOnce(&mut RuntimeState)>,
    ) -> Result<Committed, Refused> {
        let moved = |change| {
            Err(Refused {
                error: GraphCommandError::TopologyMoved,
                change,
            })
        };
        if prepared.base_generation != publisher.generation() {
            return moved(prepared);
        }
        // The authored writes recorded since the change was planned (taken
        // just now, as the publisher was locked, or before), which its
        // document lacks: recorded again on top of it.
        let Some(since) = authored::Since::of(&prepared, &self.state) else {
            return moved(prepared);
        };
        let writes = std::mem::take(&mut prepared.writes);
        // Every commit counts, even one that publishes nothing (a reload or
        // an edit batch that only writes controls): conservative. Under the
        // publisher, as a write records itself (publisher, then the log).
        PendingLog::lock(&self.pending).edited();

        let published = if !prepared.is_empty() {
            Some(self.publish_packed(publisher, prepared)?)
        } else if retain.is_none() {
            return Ok(Committed::default());
        } else if !publisher.cancel_timed(|| CancelCause::Commit) {
            return moved(prepared);
        } else {
            None
        };

        // Opened before the document changes and closed after: the authored
        // writes not yet recorded that the change replaced are forgotten.
        let fence = authored::Fence::open(&self.pending, &self.state, None, &VecDeque::new());
        let mut retain = |state: &mut RuntimeState| {
            if let Some(retain) = retain.take() {
                retain(state);
            }
        };
        let mut committed = match published {
            Some(published) => {
                let port = self.port();
                let route = |id: &str| port.to(id);
                (self.mirrors()).commit(publisher.mirror(), published, route, false, retain)
            }
            None => {
                retain(&mut self.state.lock().unwrap());
                Committed::default()
            }
        };
        let discarded = committed.discarded();
        since.rebase(&self.state, &discarded, &writes);
        fence.close(&discarded, &writes, &mut VecDeque::new());
        committed.contested = self.contested(&discarded, &writes);
        Ok(committed)
    }

    /// Publishes `prepared`, a change that edits something, with the
    /// schedules it re-resolves for surviving schedulers packed in, and
    /// records those once it has. Under the publisher, where a schedule
    /// write records itself, so each survivor re-resolves the schedule it
    /// will be playing.
    #[allow(clippy::result_large_err)] // as `Publisher::publish`
    fn publish_packed(
        &self,
        publisher: &mut Publisher,
        mut prepared: PreparedChange,
    ) -> Result<Published, Refused> {
        let refuse = |error, change| Err(Refused { error, change });
        if self.reclaimer.backlogged(publisher) {
            return refuse(GraphCommandError::QueueFull, prepared);
        }
        if let Err(error) = rebind::pack(&mut prepared) {
            return refuse(error, prepared);
        }
        // Told of now, before the audio thread installs them: what lists the
        // controls or checks a write next goes by the new range.
        let narrowed: Vec<_> = (prepared.ranges.iter())
            .filter_map(|entry| {
                Some((prepared.surfaces.get(&entry.module)?.clone(), entry.clone()))
            })
            .collect();
        let mut published = publisher.publish(prepared)?;
        for (surface, entry) in narrowed {
            let range = entry
                .range
                .map(|range| (range.min as f32, range.max as f32));
            surface.narrow(&entry.control, range);
        }
        for schedule in published.written.drain(..) {
            schedule.record();
        }
        Ok(published)
    }
}
