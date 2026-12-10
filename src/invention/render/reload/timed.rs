//! A reload timed on an offline render, as the live engine times one (see
//! [`RunningInvention::reload_at`](crate::RunningInvention::reload_at)):
//! planned when it is sent, then queued to land on a sample or a beat
//! through the render's timed-edit queue, as a timed edit batch lands (see
//! [`RenderEngine::apply_edits_at`]).
//!
//! A host running two renders of one piece plans it on the one off its
//! audio thread with [`RenderEngine::plan_reload`], which changes nothing,
//! and queues the change it returns on the one that plays with
//! [`RenderEngine::apply_reload_at`], which reads nothing of the document
//! but what changed and builds only the modules it adds or rebuilds. As it
//! lands, the render adopts its document (see [`Landing::adopt`]); the host
//! makes the same change on the other render with
//! [`RenderEngine::apply_reload`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::super::timed_edits::status_of;
use super::super::RenderEngine;
use crate::invention::names::PresentationChanges;
use crate::invention::publish::{queue_offline_adopting, OfflineRetain, QueueRefused};
use crate::invention::reload::change::{Digest, DocumentPatch};
use crate::invention::reload::commit::{stage, validate_control_updates};
use crate::invention::reload::document::{self, Running};
use crate::invention::reload::timed::{Unchained, TIMED_DEFINITIONS};
use crate::invention::runtime::control_timing::ttl_samples;
use crate::invention::runtime::timed::edit_time;
use crate::invention::runtime::GraphCommandError;
use crate::invention::state::RuntimeState;
use crate::invention::{audio_assets, Invention};
use crate::rpc::{EditWhen, RequestStatus};
use crate::{ModuleRegistry, ReloadChange, ReloadError};

impl RenderEngine {
    /// Plans a timed reload of `invention` against the loaded graph and
    /// returns the change, for [`Self::apply_reload_at`] to queue on this
    /// render or another holding the same graph. Nothing changes here: the
    /// document is validated with a throwaway build of the whole document,
    /// as [`Self::reload`] validates one, so call it off any thread that
    /// renders.
    ///
    /// Refused as [`Self::reload`] refuses a document, and also, with
    /// nothing changed, when it changes a development's definition (reload
    /// it untimed). A module it keeps whose change no condition can time (a
    /// payload, such as a melody's whole scale) is rebuilt as it lands
    /// instead, as the live engine's timed reload rebuilds one.
    pub fn plan_reload(&self, invention: Invention) -> Result<ReloadChange, ReloadError> {
        self.loaded().map_err(ReloadError::Apply)?;
        let validated =
            document::validate(invention, self.sample_rate, &ModuleRegistry::default())?;
        // Checked before planning, as the live engine checks it.
        if self.state.lock().unwrap().developments.loaded() != validated.definitions.loaded() {
            return Err(ReloadError::Invalid(TIMED_DEFINITIONS.to_string()));
        }
        self.settle_timed_writes();
        let running = Running {
            state: &self.state,
            surfaces: &self.control_surfaces,
            governed: false,
        };
        let mut plan = document::plan(&running, &validated)?;
        let unchained = Unchained {
            state: &self.state,
            control_surfaces: &self.control_surfaces,
        };
        unchained.rebuild_unchained(&mut plan, &validated.resolved);
        let state = self.state.lock().unwrap();
        let built: Vec<_> = plan.added.iter().chain(&plan.swapped).collect();
        let retained = state.document.as_ref();
        let patch = DocumentPatch::between(retained, &validated.document, &built);
        // What it changes of the layout and names as they stand now, made
        // again on them as they stand when it lands.
        let presentation = PresentationChanges::between(retained, &validated.document);
        let inline = retained.map(Invention::inline_layouts).unwrap_or_default();
        let from = Digest::topology(&state);
        drop(state);
        let dropped = validated.definitions.dropped().to_vec();
        let mut change = ReloadChange::of(&plan, from, patch, (false, dropped, validated.unplaced));
        change.presentation = Some(Box::new((presentation, inline)));
        Ok(change)
    }

    /// Queues `change`, which [`Self::plan_reload`] returned on this render
    /// or another holding the same graph, to land `when` rather than at
    /// once, unless `ttl_ms` milliseconds pass first, as the live engine's
    /// timed reload lands. Returns the queued request's status; follow it
    /// with [`Self::request_status`] or [`Self::take_request_changes`].
    ///
    /// Nothing is parsed, validated or diffed; only the modules it adds or
    /// rebuilds are built, now. Refused with nothing queued as
    /// [`Self::apply_reload`] refuses a change (this render's graph is not
    /// the one it was planned against), and as a timed edit batch is
    /// refused: when it changes no structure, adds or removes a code or
    /// agent module, names a time that can never come, writes a control
    /// that cannot be timed, or another timed edit waits.
    ///
    /// Its control updates to modules it keeps play from the sample it
    /// lands on. As it lands, the render adopts its document: the retained
    /// one is patched, a module moved or named while it waited keeps where
    /// it was moved and what it was called unless the reload moves or names
    /// it, and an authored write recorded while it waited, to a module it
    /// keeps and a control it does not update, is recorded again on top (of
    /// the latest few dozen such writes; an older one plays on, but the
    /// document holds the reload's value), and one to a control it updates
    /// that the write was kept over is recorded as its copy plays on. A
    /// write made on this render after the change was planned and before it
    /// is queued is not: the document holds the planner's values for the
    /// modules the change touches, as after [`Self::apply_reload`]. While it
    /// waits, any other edit, batch or reload cancels it, as does an
    /// authored write to a module it rebuilds or removes, or loading or
    /// resetting the render.
    pub fn apply_reload_at(
        &self,
        mut change: ReloadChange,
        when: &EditWhen,
        ttl_ms: Option<u64>,
    ) -> Result<RequestStatus, ReloadError> {
        let time = edit_time(when, None).map_err(ReloadError::Apply)?;
        let graph = self.loaded().map_err(ReloadError::Apply)?;
        self.settle_timed_writes();
        if change.developments {
            return Err(ReloadError::Invalid(TIMED_DEFINITIONS.to_string()));
        }
        let mut plan = change.take_plan();
        let mut patch = std::mem::take(&mut change.document);
        patch.rejoin(plan.added.iter().chain(&plan.swapped));
        let (epoch, origin) = {
            let state = self.state.lock().unwrap();
            let drifted = Digest::topology(&state) != change.from
                || (state.document.is_none() && !patch.is_whole());
            if drifted {
                return Err(ReloadError::Apply(GraphCommandError::TopologyMoved));
            }
            super::carried_here(&mut plan, &state, &self.registry);
            let origin = state.source_path().map(PathBuf::from);
            (state.authored_epoch, origin)
        };
        let built = self.build(&self.registry, &plan)?;
        let updates = std::mem::take(&mut plan.control_updates);
        let stopped = (plan.removed.iter().cloned())
            .chain(plan.swapped.iter().map(|spec| spec.id.clone()))
            .collect();
        // Known once it is staged: the modules taking over their instance
        // play on, so what was authored to them while it waited stays.
        let carried = Arc::new(Mutex::new(Vec::new()));
        let landing = Landing {
            patch,
            presentation: change.presentation.take(),
            refreshed: std::mem::take(&mut plan.refreshed_configs),
            dropped: std::mem::take(&mut change.dropped),
            updated: (updates.iter())
                .map(|(module_id, key, _)| (module_id.clone(), key.clone()))
                .collect(),
            stopped,
            carried: Arc::clone(&carried),
            since: (epoch, origin),
        };
        let retain: OfflineRetain = Box::new(move |state: &mut RuntimeState| landing.adopt(state));
        let ttl = ttl_samples(self.sample_rate, ttl_ms);
        let targets = (
            &self.control_surfaces,
            &self.module_ports,
            &self.state,
            &self.handles,
        );
        let mut built = Some(built);
        let queued = queue_offline_adopting(graph, targets, (time, ttl), Some(retain), |change| {
            let (swapped, added) = built.take().expect("staged once");
            let writes =
                (updates.iter()).map(|(id, key, value)| (id.as_str(), key.as_str(), value));
            stage(change, &plan, swapped, added, writes)?;
            *carried.lock().unwrap() = change.carried().map(String::from).collect();
            validate_control_updates(change.surfaces(), updates.clone())
        });
        // Modules built for a change that never got its turn drop here,
        // after the graph's lock.
        drop(built);
        let id = queued.map_err(|refused| match refused {
            QueueRefused::Prepare(error) | QueueRefused::Queue(error) => ReloadError::Apply(error),
        })?;
        Ok(status_of(graph, id).expect("a reload just queued has a status"))
    }
}

/// What a timed reload's render adopts as it lands, beside the graph's
/// mirrors (see `publish::offline_timed`).
struct Landing {
    patch: DocumentPatch,
    presentation: Option<Box<(PresentationChanges, crate::invention::layout::InlineLayouts)>>,
    refreshed: Vec<(String, serde_json::Value)>,
    /// The overrides the document's settling dropped, by key.
    dropped: Vec<String>,
    /// The controls it updates on modules it keeps, as it lands.
    updated: Vec<(String, String)>,
    /// The modules it removes or rebuilds.
    stopped: Vec<String>,
    /// Of those, the ones rebuilt taking over the instance they replace.
    carried: Arc<Mutex<Vec<String>>>,
    /// How many authored writes the document had recorded as it was
    /// queued, and the file it was then read from.
    since: (u64, Option<PathBuf>),
}

impl Landing {
    /// Makes `state` hold the reload as it lands: its configs and
    /// document, with what changed while it waited carried over, as the
    /// live engine's timed reload retains its document. An authored write
    /// kept over a control it updates is not among them: its copy plays on
    /// after it lands, and is recorded as it applies (see
    /// `keep_offline_authored`).
    fn adopt(self, state: &mut RuntimeState) {
        let (epoch, origin) = self.since;
        // The writes recorded while it waited, which its document lacks.
        let waited = state.authored_epoch.saturating_sub(epoch);
        let since = state.authored_log.latest(waited);
        for (module_id, config) in self.refreshed {
            if let Some(info) = state.modules.get_mut(&module_id) {
                info.config = config;
            }
        }
        // Every module's config is the document's now.
        state.written_since.clear();
        state.developments = state.developments.with_dropped(self.dropped);
        patch_document(state, self.patch, self.presentation.as_deref());
        let carried = std::mem::take(&mut *self.carried.lock().unwrap());
        let replaced = |module_id: &str, key: &str| {
            let updated = |(id, updated): &(String, String)| id == module_id && updated == key;
            let stopped = self.stopped.iter().any(|id| id == module_id)
                && !carried.iter().any(|id| id == module_id);
            stopped || self.updated.iter().any(updated)
        };
        for (module_id, key, value) in since {
            if replaced(&module_id, &key) {
                continue;
            }
            let (from, to) = (origin.as_deref(), state.source_path());
            let asset = state.names_audio(&module_id, &key);
            let value = audio_assets::rebase_asset_write(from, to, asset, &value);
            state.record_authored_control(&module_id, &key, &value);
        }
    }
}

/// Patches `state`'s retained document with `patch`, and, given the
/// `presentation` a timed reload changes (with the inline layouts it was
/// planned against), carries over the layout and names the document has as
/// it is patched, that presentation made on top.
pub(super) fn patch_document(
    state: &mut RuntimeState,
    patch: DocumentPatch,
    presentation: Option<&(PresentationChanges, crate::invention::layout::InlineLayouts)>,
) {
    let current = presentation.and(state.document.as_ref().map(Invention::presented));
    patch.apply(&mut state.document);
    if let (Some(document), Some(current), Some((changes, base))) =
        (state.document.as_mut(), current, presentation)
    {
        document.carry_presented(&current, (changes, base));
    }
}

#[cfg(test)]
#[path = "timed_tests.rs"]
mod tests;
