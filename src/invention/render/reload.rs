//! A reload on an offline render: a new document applied to the loaded
//! graph as the live engine applies one (see
//! [`RunningInvention::reload`](crate::RunningInvention::reload)), from the
//! same plan, so unchanged modules keep their phase and state and the
//! render goes on from where it was.
//!
//! A host running two renders of one piece, one off its audio thread that
//! answers and one on it that plays, reloads the first with
//! [`RenderEngine::reload`] and makes the [`ReloadChange`] it returns on the
//! second with [`RenderEngine::apply_reload`], which reads only what
//! changed.

mod timed;

use super::RenderEngine;
use crate::invention::builder::{resolve_invention_assets, InventionBuilder};
use crate::invention::graph::SignalGraph;
use crate::invention::publish::{edit_offline_adopting, BuiltModule, Committed, GraphChange};
use crate::invention::reload::change::{before, Digest, DocumentPatch};
use crate::invention::reload::commit::{
    keep_failed, planned_report, stage, validate_control_updates, write_updates, Adopted,
};
use crate::invention::reload::document::{self, Running, ValidatedDocument};
use crate::invention::reload::{count_only, ReloadPlan};
use crate::invention::runtime::GraphCommandError;
use crate::invention::state::RuntimeState;
use crate::{
    ControlValue, DevelopmentDefinitions, Invention, ModuleRegistry, ModuleSpec, ReloadChange,
    ReloadError, ReloadReport, Reloaded,
};
use std::sync::{Arc, Mutex};

/// A control update on a module a reload keeps: its module, key and value.
type ControlUpdate = (String, String, ControlValue);

/// The modules built for a plan, in the order it lists each.
struct Built {
    swapped: Vec<BuiltModule>,
    added: Vec<BuiltModule>,
}

/// A plan as committed: its control updates, checked against the graph the
/// commit left and still to be written, and its builds' warnings.
struct Made {
    committed: Committed,
    control_updates: Vec<ControlUpdate>,
    warnings: Vec<String>,
}

impl RenderEngine {
    /// Reloads `invention` into the loaded graph as the live engine does:
    /// the document is validated with a throwaway build of the whole
    /// document, so a parse, port, config or development error is refused
    /// as [`ReloadError::Invalid`] with nothing changed; its difference is
    /// planned against the graph and made as one change, refused as
    /// [`ReloadError::Apply`] with nothing changed when it cannot be
    /// prepared. Modules the difference leaves keep their state; a config
    /// change expressible as controls is written to the module that keeps
    /// playing; a module whose type, config or development changed
    /// otherwise is rebuilt. A pending timed edit is cancelled, as any
    /// other edit cancels it.
    ///
    /// The render adopts the document, its development definitions and
    /// their registry. [`Self::reset`] still loads the invention last
    /// loaded. It validates and plans on the calling thread: call it from
    /// a thread that may take the time of a whole build, never one that
    /// renders. Returns the report and the change, for another render
    /// holding the same graph to make with [`Self::apply_reload`].
    pub fn reload(&mut self, invention: Invention) -> Result<Reloaded, ReloadError> {
        let graph = self.loaded().map_err(ReloadError::Apply)?.clone();
        // A render's loads build from the built-in types.
        let validated =
            document::validate(invention, self.sample_rate, &ModuleRegistry::default())?;
        let mut plan = self.difference(&validated)?;
        // The graph and document it is planned against; the writes that
        // fail are each render's own to keep.
        let (from, developments, patch) = {
            let state = self.state.lock().unwrap();
            let developments = state.developments.loaded() != validated.definitions.loaded();
            let patch = document_patch(&state, &plan, &validated.document);
            (Digest::topology(&state), developments, patch)
        };
        let built = self.build(&validated.registry, &plan)?;
        let refreshed = std::mem::take(&mut plan.refreshed_configs);
        let ValidatedDocument {
            document,
            registry,
            definitions,
            unplaced,
            ..
        } = validated;
        let dropped = definitions.dropped().to_vec();
        // Adopted in the same step as the change, as the live reload adopts
        // its document: no edit commits between the two.
        let adopted = Adopted::new(
            Some(&registry),
            Some(definitions),
            Some(document),
            refreshed.clone(),
        );
        let mut previous = None;
        let adopt = |state: &mut RuntimeState| previous = adopted.adopt(state);
        let updates = plan.control_updates.clone();
        let made = self.commit(&graph, &plan, updates, built, adopt)?;
        self.registry = registry;

        plan.refreshed_configs = refreshed;
        let change = ReloadChange::of(&plan, from, patch, (developments, dropped, unplaced));
        let (committed, mut report, kept) = self.write_updates(&plan, made);
        keep_failed(&self.state, kept, previous, true);
        self.follow_up(committed);
        report.warnings.extend(change.unplaced.iter().cloned());
        Ok(Reloaded { report, change })
    }

    /// Makes `change`, which [`Self::reload`] returned on another render
    /// holding the same graph, as that reload made it there: nothing is
    /// parsed, validated or diffed, and nothing is built but the modules it
    /// adds or rebuilds. Beside the commit, which compiles the graph as an
    /// edit batch's does, its work follows the size of the change, not of
    /// the document, so a host may call it between two renders on the
    /// thread that renders. The retained document is patched in place, so
    /// a later edit, authored write or reset sees the reloaded one (where
    /// the change respecifies a module, the planner's values, though one
    /// written on this render alone plays until written again). Only a
    /// change to the document's development definitions loads them again,
    /// from the whole document, as the planning render loaded them (a
    /// definition in a file is read again).
    ///
    /// Changes are made once each, in the order the planning render made
    /// them: a change made twice, or out of turn, on a graph it leaves as
    /// it was (a module rebuilt in place) is not told apart. When this
    /// render's graph is not the one `change` was planned against (its
    /// modules, their types and connections), the two have drifted: it is
    /// refused as
    /// [`ReloadError::Apply`]`(`[`GraphCommandError::TopologyMoved`]`)`
    /// before anything is built, and this render plays on as it was. Its
    /// control writes are made and checked here: one that fails here is
    /// reported failed and its module keeps its value, as on a reload.
    /// Written values are not compared: a value written on this render
    /// alone stays until a write or a reload's own update replaces it.
    pub fn apply_reload(&mut self, mut change: ReloadChange) -> Result<ReloadReport, ReloadError> {
        let graph = self.loaded().map_err(ReloadError::Apply)?.clone();
        self.settle_timed_writes();
        let (mut plan, patch, whole, definitions, replaced) = {
            let state = self.state.lock().unwrap();
            let (plan, patch) = self.accept(&mut change, &state)?;
            // Only a change to the developments reads the whole document.
            let whole = change.developments.then(|| state.document.clone());
            let replaced = patch.held(state.document.as_ref(), &plan.control_updates);
            let definitions = state.developments.with_dropped(change.dropped.clone());
            (plan, patch, whole, definitions, replaced)
        };
        let mut patch = Some(patch);
        let refreshed = std::mem::take(&mut plan.refreshed_configs);
        let (adopted, registry) = match whole {
            None => (Adopted::new(None, Some(definitions), None, refreshed), None),
            Some(mut document) => {
                if let Some(patch) = patch.take() {
                    patch.apply(&mut document);
                }
                let document = document.expect("a whole patch makes a document");
                let (registry, definitions) = self.redefined(&document, change.dropped.clone())?;
                let adopted = Adopted::new(
                    Some(&registry),
                    Some(definitions),
                    Some(document),
                    refreshed,
                );
                (adopted, Some(registry))
            }
        };
        let built = self.build(registry.as_ref().unwrap_or(&self.registry), &plan)?;
        let mut previous = None;
        let presentation = change.presentation.take();
        let adopt = |state: &mut RuntimeState| {
            previous = adopted.adopt(state);
            if let Some(patch) = patch {
                // Every module's config is the document's now.
                state.written_since.clear();
                timed::patch_document(state, patch, presentation.as_deref());
            }
        };
        let updates = std::mem::take(&mut plan.control_updates);
        let made = self.commit(&graph, &plan, updates, built, adopt)?;
        if let Some(registry) = registry {
            self.registry = registry;
        }

        let (committed, mut report, kept) = self.write_updates(&plan, made);
        report.unchanged = change.unchanged;
        if previous.is_none() && !kept.is_empty() {
            // What the document held before, only for a write that failed.
            let state = self.state.lock().unwrap();
            previous = state.document.as_ref().map(|now| before(now, replaced));
        }
        keep_failed(&self.state, kept, previous, true);
        self.follow_up(committed);
        report.warnings.extend(change.unplaced);
        Ok(report)
    }

    /// What `validated` changes of the loaded graph, planned once what the
    /// last renders applied is recorded.
    fn difference(&self, validated: &ValidatedDocument) -> Result<ReloadPlan, ReloadError> {
        self.settle_timed_writes();
        let running = Running {
            state: &self.state,
            surfaces: &self.control_surfaces,
            governed: false,
        };
        document::plan(&running, validated)
    }

    /// Takes the plan and the document's patch out of `change`, to make on
    /// this render, whose state is `state`. Refused as
    /// [`GraphCommandError::TopologyMoved`] when the graph is not the one it
    /// was planned against, or there is no document here to patch.
    fn accept(
        &self,
        change: &mut ReloadChange,
        state: &RuntimeState,
    ) -> Result<(ReloadPlan, DocumentPatch), ReloadError> {
        let mut plan = change.take_plan();
        let mut patch = std::mem::take(&mut change.document);
        patch.rejoin(plan.added.iter().chain(&plan.swapped));
        let drifted = Digest::topology(state) != change.from
            || (state.document.is_none() && !patch.is_whole());
        if drifted {
            return Err(ReloadError::Apply(GraphCommandError::TopologyMoved));
        }
        keep_carried_here(&mut plan, state, &self.registry);
        Ok((plan, patch))
    }

    /// The registry and definitions of `document`, whose development
    /// definitions changed: loaded and registered on the built-in types.
    fn redefined(
        &self,
        document: &Invention,
        dropped: Vec<String>,
    ) -> Result<(Arc<ModuleRegistry>, DevelopmentDefinitions), ReloadError> {
        let invalid = |error: Box<dyn std::error::Error>| ReloadError::Invalid(error.to_string());
        let (resolved, loaded) =
            resolve_invention_assets(document.clone(), None, None).map_err(invalid)?;
        let definitions = DevelopmentDefinitions::of(loaded.clone()).with_dropped(dropped);
        let registry = InventionBuilder::with_registry(self.sample_rate, ModuleRegistry::default())
            .with_loaded(loaded)
            .register_developments_only(&resolved)
            .map_err(invalid)?;
        Ok((Arc::new(registry), definitions))
    }

    /// The modules `plan` rebuilds and adds, built from `registry` before
    /// the graph's lock, as a batch's modules are.
    fn build(&self, registry: &ModuleRegistry, plan: &ReloadPlan) -> Result<Built, ReloadError> {
        let build = |spec: &ModuleSpec| {
            let (id, kind, config) = (&spec.id, &spec.module_type, &spec.config);
            GraphChange::build(registry, self.sample_rate, id, kind, config)
        };
        let built = |specs: &[ModuleSpec]| specs.iter().map(build).collect::<Result<Vec<_>, _>>();
        let swapped = built(&plan.swapped).map_err(ReloadError::Apply)?;
        let added = built(&plan.added).map_err(ReloadError::Apply)?;
        Ok(Built { swapped, added })
    }

    /// Makes `plan` with the modules `built` for it in one commit that
    /// calls `adopt` in the same step, and `updates`, its control updates.
    fn commit(
        &self,
        graph: &Arc<Mutex<SignalGraph>>,
        plan: &ReloadPlan,
        updates: Vec<ControlUpdate>,
        Built { swapped, added }: Built,
        adopt: impl FnOnce(&mut RuntimeState),
    ) -> Result<Made, ReloadError> {
        let warnings = (swapped.iter().chain(&added))
            .flat_map(|module| module.warnings.iter().cloned())
            .collect();
        let mut control_updates = Vec::new();
        let mirrors = self.mirrors();
        let settle = || self.settle_timed_writes();
        let edit = |change: &mut GraphChange| {
            let writes =
                (updates.iter()).map(|(id, key, value)| (id.as_str(), key.as_str(), value));
            stage(change, plan, swapped, added, writes)?;
            control_updates = validate_control_updates(change.surfaces(), updates)?;
            Ok(())
        };
        let committed = edit_offline_adopting(graph, mirrors, (false, &settle), edit, Some(adopt))
            .map_err(ReloadError::Apply)?;
        Ok(Made {
            committed,
            control_updates,
            warnings,
        })
    }

    /// Writes the control updates of `plan`, as `made`, and reports it all,
    /// each write that fails among the report's failures; returns those too
    /// with the value each module keeps, for [`keep_failed`].
    fn write_updates(
        &self,
        plan: &ReloadPlan,
        made: Made,
    ) -> (Committed, ReloadReport, Vec<ControlUpdate>) {
        let Made {
            committed,
            control_updates,
            warnings,
        } = made;
        let mut report = planned_report(plan, &control_updates, warnings);
        report.carried = committed.carried.clone();
        let snapshot = self.snapshot();
        let read = |module_id: &str, key: &str| {
            let surfaces = self.control_surfaces.lock().unwrap();
            let surface = (surfaces.get(module_id))
                .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?;
            surface
                .get_control(key)
                .map_err(GraphCommandError::ControlError)
        };
        let contested = &committed.contested;
        let kept = write_updates(&snapshot, &read, control_updates, contested, &mut report);
        (committed, report, kept)
    }
}

/// What `plan`, made to turn the document `state` retains into `document`,
/// changes of it.
fn document_patch(state: &RuntimeState, plan: &ReloadPlan, document: &Invention) -> DocumentPatch {
    let built: Vec<_> = plan.added.iter().chain(&plan.swapped).collect();
    DocumentPatch::between(state.document.as_ref(), document, &built)
}

/// Keeps, of what `plan` carries, only the modules whose change is
/// count-only against this render's own config too: a change planned on
/// another render compared its config, which this one's may not match (a
/// value authored here alone), and the configs are not in the digest.
fn keep_carried_here(plan: &mut ReloadPlan, state: &RuntimeState, registry: &ModuleRegistry) {
    let swapped = &plan.swapped;
    plan.carried.retain(|id| {
        let (Some(running), Some(spec)) = (
            state.modules.get(id),
            swapped.iter().find(|spec| spec.id == *id),
        ) else {
            return false;
        };
        let keys = registry.config_keys(&running.module_type);
        let kind = |key: &str| keys.iter().find(|k| k.key == key).map(|k| k.kind);
        running.module_type == spec.module_type && count_only(&running.config, &spec.config, &kind)
    });
}
