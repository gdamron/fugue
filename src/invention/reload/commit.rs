//! Preparing and committing a reload plan as one atomic graph change.
//!
//! [`RunningInvention::prepare_plan`] does every fallible step off the audio
//! thread and changes nothing visible; [`RunningInvention::commit_prepared`]
//! publishes the result as one topology change and then updates the
//! runtime's mirrors, control values, registry, and document. Reload uses
//! both; other whole-graph edits can reuse them.

use super::{ControlFailure, DevelopmentDefinitions, ReloadPlan, ReloadReport};
use crate::invention::orchestration::RuntimeSnapshot;
use crate::invention::piece_controls::PieceChange;
use crate::invention::publish::{
    edge, BuiltModule, Contested, GraphChange, PreparedChange, SurfaceMap,
};
use crate::invention::runtime::{GraphCommandError, RunningInvention};
use crate::invention::state::RuntimeState;
use crate::rpc::{truncate_on_char_boundary, MODULE_ERROR_BYTES};
use crate::{ControlValue, Invention, ModuleRegistry};
use std::sync::{Arc, Mutex};

/// A plan prepared off the audio thread, ready to commit.
pub(crate) struct PreparedCommit {
    pub(super) change: PreparedChange,
    /// Becomes the retained document on commit, when given.
    pub(super) document: Option<Invention>,
    /// Registry and development definitions to adopt on commit, when the
    /// change was built against new ones.
    pub(super) adopt: Option<(Arc<ModuleRegistry>, DevelopmentDefinitions)>,
    /// Validated control writes on surviving modules, values coerced to
    /// their controls' kinds.
    pub(super) control_updates: Vec<(String, String, ControlValue)>,
    pub(super) refreshed_configs: Vec<(String, serde_json::Value)>,
    /// The lockfile that governed preparing it, which the graph is built
    /// under from the commit on.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) built_under: crate::pkg::lock::Governance,
    pub(super) report: ReloadReport,
}

impl PreparedCommit {
    /// The commit, planned from the retained document at `authored`, the
    /// epoch read before planning: authored writes recorded since are kept
    /// over its document (see `PreparedChange::authored_at`).
    pub(super) fn planned_at(mut self, authored: u64) -> Self {
        self.change.authored_at = Some(authored);
        self
    }
}

impl RunningInvention {
    /// Prepares `plan` without changing anything visible: builds added and
    /// swapped modules (against `adopt`'s registry when given, otherwise the
    /// current one), attaches schedulers against the directory as the plan
    /// will leave it, compiles the complete next topology, and validates
    /// every control update against that directory (see
    /// [`crate::ControlSurface::validate_control`]).
    ///
    /// `base_generation` is [`crate::invention::publish::LiveGraph::generation`]
    /// read before `plan` was made. When the graph has changed since, the
    /// plan is stale and preparation fails with
    /// [`GraphCommandError::TopologyMoved`]; a change after preparation is
    /// refused the same way on commit. Plan again from the same document.
    ///
    /// `document`, when given, becomes the retained document on commit.
    pub(crate) fn prepare_plan(
        &self,
        base_generation: u64,
        mut plan: ReloadPlan,
        document: Option<Invention>,
        adopt: Option<(Arc<ModuleRegistry>, DevelopmentDefinitions)>,
    ) -> Result<PreparedCommit, GraphCommandError> {
        let registry = match &adopt {
            Some((registry, _)) => registry.clone(),
            // Only a reload adopts a registry, and reloads are serialized
            // by `&mut self`, so this one stays current to the commit.
            None => self.registry(),
        };
        let build = |spec: &crate::invention::ModuleSpec| {
            let ranges = plan.ranges_of(&spec.id);
            let spec = (spec.id.as_str(), spec.module_type.as_str(), &spec.config);
            GraphChange::build_within(&registry, self.sample_rate, spec, &ranges)
        };
        let swapped = plan
            .swapped
            .iter()
            .map(build)
            .collect::<Result<Vec<_>, _>>()?;
        let added = plan
            .added
            .iter()
            .map(build)
            .collect::<Result<Vec<_>, _>>()?;
        let warnings = swapped
            .iter()
            .chain(&added)
            .flat_map(|built| built.warnings.iter())
            .chain(plan.set_aside.iter().map(|(_, warning)| warning))
            .cloned()
            .collect();

        let writes = plan
            .control_updates
            .iter()
            .map(|(id, key, value)| (id.as_str(), key.as_str(), value));
        let change = self.stage_plan(base_generation, &plan, swapped, added, writes)?;
        let updates = std::mem::take(&mut plan.control_updates);
        let control_updates = validate_control_updates(&change.surfaces, updates)?;

        let report = planned_report(&plan, &control_updates, warnings);
        Ok(PreparedCommit {
            change,
            document,
            adopt,
            control_updates,
            refreshed_configs: plan.refreshed_configs,
            #[cfg(not(target_arch = "wasm32"))]
            built_under: crate::pkg::lock::governing(),
            report,
        })
    }

    /// Stages `plan` (see [`stage`], which takes the same modules and
    /// writes) in a change begun against the current topology, and prepares
    /// it (see [`GraphChange::prepare`]).
    ///
    /// Fails with [`GraphCommandError::TopologyMoved`] when the graph has
    /// changed since `base_generation`, and with the preparation's error when
    /// a connection or schedule does not resolve; either way nothing visible
    /// changed.
    pub(crate) fn stage_plan<'a>(
        &self,
        base_generation: u64,
        plan: &ReloadPlan,
        swapped: Vec<BuiltModule>,
        added: Vec<BuiltModule>,
        writes: impl IntoIterator<Item = (&'a str, &'a str, &'a ControlValue)>,
    ) -> Result<PreparedChange, GraphCommandError> {
        let mut change = self.live.begin();
        if change.base_generation != base_generation {
            return Err(GraphCommandError::TopologyMoved);
        }
        let written = stage(&mut change, plan, swapped, added, writes)?;
        let mut prepared = change.prepare()?;
        prepared.writes = written;
        // A control of the piece's own that starts anew is written too.
        let started = prepared.piece.iter().flat_map(PieceChange::started);
        prepared.writes.extend(started);
        Ok(prepared)
    }

    /// Publishes a prepared plan as one topology change, then commits the
    /// runtime's mirrors, adopts any new registry and definitions, writes
    /// the plan's control updates on surviving modules, retains the
    /// document, and starts or stops scripts and agents.
    ///
    /// Fails, with nothing changed, only when another change published since
    /// the plan was prepared ([`GraphCommandError::TopologyMoved`]), even one
    /// whose topology is unchanged, or the audio thread is gone. The
    /// document, refreshed configs, and new registry are adopted in the same
    /// step as the publication, so no other edit can land between them, and
    /// an edit that built against the previous registry is built again.
    /// Control updates are written right after the publication is queued. A
    /// declared control's update is a request behind it and never leads the
    /// new topology; an undeclared control's may lead by up to one block. A
    /// validated update that still fails when written keeps the module's
    /// previous value, is moved from the report's `controls_updated` to its
    /// `controls_failed`, and the retained document keeps what it authored
    /// for the control before the reload, so the next reload tries it again
    /// (see `RuntimeState::restore_authored_control`).
    pub(crate) fn commit_prepared(
        &mut self,
        prepared: PreparedCommit,
    ) -> Result<ReloadReport, GraphCommandError> {
        let PreparedCommit {
            change,
            document,
            adopt,
            control_updates,
            refreshed_configs,
            #[cfg(not(target_arch = "wasm32"))]
            built_under,
            mut report,
        } = prepared;
        let (registry, definitions) = adopt.unzip();
        let adopted = Adopted::new(registry.as_ref(), definitions, document, refreshed_configs);
        // The document as it was before the commit, when the commit replaced
        // it, or the one it kept; read back only should a write fail when
        // made. `None` when there was none: a failing control is then left
        // unauthored, to its default.
        let (mut previous, replaces) = (None, adopted.document.is_some());
        // Authored writes wait until the carried values are written, as an
        // edit batch's do (see `commit_edits`).
        let live = self.live.clone();
        let authoring = live.authoring();
        let committed = self.live.commit_adopting(change, registry, |state| {
            previous = adopted.adopt(state);
            #[cfg(not(target_arch = "wasm32"))]
            {
                state.built_under = built_under;
            }
        })?;

        report.carried = committed.carried.clone();
        let snapshot = self.snapshot();
        let read = |module_id: &str, key: &str| self.get_control(module_id, key);
        let kept = write_updates(
            &snapshot,
            &read,
            control_updates,
            &committed.contested,
            &mut report,
        );
        drop(authoring);
        keep_failed(&self.state, kept, previous, replaces);
        self.follow_up(committed);
        Ok(report)
    }
}

/// What a committed reload's engine state takes in the same step as its
/// graph: the new registry's keys, the document and its definitions, and
/// the configs of the modules whose change it made as control updates.
pub(crate) struct Adopted {
    replacing: Option<crate::registry::ReplacingKeys>,
    audio: Option<crate::invention::audio_assets::AudioControls>,
    definitions: Option<DevelopmentDefinitions>,
    pub(crate) document: Option<Invention>,
    refreshed_configs: Vec<(String, serde_json::Value)>,
}

impl Adopted {
    pub(crate) fn new(
        registry: Option<&Arc<ModuleRegistry>>,
        definitions: Option<DevelopmentDefinitions>,
        document: Option<Invention>,
        refreshed_configs: Vec<(String, serde_json::Value)>,
    ) -> Self {
        Self {
            replacing: registry.map(|registry| crate::registry::ReplacingKeys::of(registry)),
            audio: (registry.cloned()).map(crate::invention::audio_assets::AudioControls::of),
            definitions,
            document,
            refreshed_configs,
        }
    }

    /// Makes `state` hold it, and returns the document it replaced.
    pub(crate) fn adopt(self, state: &mut RuntimeState) -> Option<Invention> {
        if let Some(replacing) = self.replacing {
            state.replacing = replacing;
        }
        if let Some(audio) = self.audio {
            state.audio = audio;
        }
        adopt_configs(state, self.document.is_some(), self.refreshed_configs);
        let previous = self
            .document
            .and_then(|document| state.document.replace(document));
        // With the document they were loaded from, so a reader never
        // sees one without the other.
        if let Some(definitions) = self.definitions {
            state.developments = definitions;
        }
        previous
    }
}

/// Makes `state` hold the configs `refreshed` of the modules a reload keeps
/// under new ones, by id. With a new `document`, every module's config is
/// then the document's: none holds a write made since.
pub(super) fn adopt_configs(
    state: &mut RuntimeState,
    document: bool,
    refreshed: Vec<(String, serde_json::Value)>,
) {
    if document {
        state.written_since.clear();
    }
    for (module_id, config) in refreshed {
        if let Some(info) = state.modules.get_mut(&module_id) {
            info.config = config;
        }
    }
}

/// Makes `plan`'s structural changes in `change`, begun against the graph
/// it was planned from: `swapped` and `added` are the modules built for
/// `plan.swapped` and `plan.added`, in the same order. `writes` names the
/// control updates its caller makes once the change commits, so a
/// surviving scheduler whose target the plan rebuilds or removes
/// re-resolves the schedule written to it (see
/// [`GraphChange::reschedule`]); they are returned as `(module, key)`.
pub(crate) fn stage<'a>(
    change: &mut GraphChange,
    plan: &ReloadPlan,
    swapped: Vec<BuiltModule>,
    added: Vec<BuiltModule>,
    writes: impl IntoIterator<Item = (&'a str, &'a str, &'a ControlValue)>,
) -> Result<Vec<(String, String)>, GraphCommandError> {
    for conn in &plan.removed_connections {
        change.disconnect(edge(&conn.from, &conn.from_port, &conn.to, &conn.to_port));
    }
    // A swap keeps the module's connections whose ports it still has.
    for (spec, module) in plan.swapped.iter().zip(swapped) {
        if plan.carried.contains(&spec.id) {
            change.upsert_carried(&spec.id, module);
        } else if plan.kept.contains(&spec.id) {
            change.upsert_kept(&spec.id, module);
        } else {
            change.upsert(&spec.id, module);
        }
    }
    for module_id in &plan.removed {
        change.remove(module_id);
    }
    for (spec, module) in plan.added.iter().zip(added) {
        change.upsert(&spec.id, module);
    }
    for conn in &plan.added_connections {
        change.connect_listed(edge(&conn.from, &conn.from_port, &conn.to, &conn.to_port))?;
    }
    for entry in &plan.narrowed {
        change.narrow(entry);
    }
    if let Some(piece) = &plan.piece {
        change.declare(piece.clone());
    }
    let mut written = Vec::new();
    for (id, key, value) in writes {
        if let ("schedule", Ok(json)) = (key, value.as_string()) {
            change.reschedule(id, json);
        }
        written.push((id.to_owned(), key.to_owned()));
    }
    Ok(written)
}

/// What a reload that `plan` makes reports before it commits: the
/// controls it updates are `control_updates`, already validated, and
/// `warnings` what its modules' configs had set aside.
pub(crate) fn planned_report(
    plan: &ReloadPlan,
    control_updates: &[(String, String, ControlValue)],
    warnings: Vec<String>,
) -> ReloadReport {
    ReloadReport {
        added: plan.added.iter().map(|spec| spec.id.clone()).collect(),
        removed: plan.removed.clone(),
        swapped: plan.swapped.iter().map(|spec| spec.id.clone()).collect(),
        carried: plan.carried.clone(),
        controls_updated: control_updates
            .iter()
            .map(|(module_id, key, _)| format!("{module_id}.{key}"))
            .collect(),
        controls_failed: Vec::new(),
        connections_added: plan.added_connections.len(),
        connections_removed: plan.removed_connections.len(),
        unchanged: plan.unchanged.len(),
        warnings,
    }
}

/// Writes a committed reload's validated `control_updates` on the modules
/// it kept, through `snapshot`, quietly and unrecorded: carrying authored
/// values into the rebuilt graph is reconstruction, not a live change, and
/// the retained document already holds each value. Recorded as it applies,
/// though, if a timed write `contested` it. A write that fails when made
/// leaves the module its previous value: it moves from `report`'s
/// `controls_updated` to its `controls_failed`, and is returned with the
/// value the module keeps (`read`), for [`keep_failed`].
pub(crate) fn write_updates(
    snapshot: &RuntimeSnapshot,
    read: &dyn Fn(&str, &str) -> Result<ControlValue, GraphCommandError>,
    control_updates: Vec<(String, String, ControlValue)>,
    contested: &Contested,
    report: &mut ReloadReport,
) -> Vec<(String, String, ControlValue)> {
    let mut kept = Vec::new();
    for (module_id, key, value) in control_updates {
        let written = snapshot.set_control_committed((&module_id, &key), value, contested);
        if let Err(error) = written {
            // The topology is already published; the module keeps its
            // previous value rather than failing a change that landed.
            let label = format!("{module_id}.{key}");
            report.controls_updated.retain(|updated| *updated != label);
            // An event (a clock's reset on reload) fires; it holds no
            // value for the document to keep.
            let event = snapshot.is_event(&module_id, &key);
            if let (false, Ok(actual)) = (event, read(&module_id, &key)) {
                kept.push((module_id.clone(), key.clone(), actual));
            }
            let mut error = match error {
                GraphCommandError::ControlError(message) => message,
                other => other.to_string(),
            };
            truncate_on_char_boundary(&mut error, MODULE_ERROR_BYTES);
            report.controls_failed.push(ControlFailure {
                module_id,
                key,
                error,
            });
        }
    }
    kept
}

/// Keeps in `state`'s retained document, for each control in `kept`, what
/// it authored for the control before the reload (`previous`, the document
/// the reload replaced when it `replaces` one), so the next reload tries
/// the write again (see `RuntimeState::restore_authored_control`). Per
/// key, so an edit landing since the commit keeps its own changes.
pub(crate) fn keep_failed(
    state: &Mutex<RuntimeState>,
    kept: Vec<(String, String, ControlValue)>,
    mut previous: Option<Invention>,
    replaces: bool,
) {
    if !kept.is_empty() {
        let mut state = state.lock().unwrap();
        if !replaces {
            previous = state.document.clone();
        }
        for (module_id, key, actual) in &kept {
            let control = (module_id.as_str(), key.as_str());
            state.restore_authored_control(previous.as_ref(), control, actual);
        }
    }
    // The old document drops here, off the publisher's lock.
    drop(previous);
}

/// Coerces each control update to its control's kind and validates it
/// against `surfaces`, the directory a change leaves, failing on the first
/// refusal.
pub(crate) fn validate_control_updates(
    surfaces: &SurfaceMap,
    updates: Vec<(String, String, ControlValue)>,
) -> Result<Vec<(String, String, ControlValue)>, GraphCommandError> {
    updates
        .into_iter()
        .map(|(module_id, key, value)| {
            let surface = surfaces.get(&module_id).ok_or_else(|| {
                GraphCommandError::ControlError(format!(
                    "{module_id}.{key}: module has no controls"
                ))
            })?;
            let value = surface.coerce_value(&key, value);
            surface
                .validate_control(&key, &value, surfaces)
                .map_err(|error| {
                    GraphCommandError::ControlError(format!("{module_id}.{key}: {error}"))
                })?;
            Ok((module_id, key, value))
        })
        .collect()
}

#[cfg(test)]
mod tests;
