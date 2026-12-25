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
#[cfg(test)]
mod told_tests;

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
use std::path::PathBuf;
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
        let mut report = self.finish(&plan, made, |_| previous);
        report.warnings.extend(change.unplaced.iter().cloned());
        Ok(Reloaded { report, change })
    }

    /// Makes `change`, which [`Self::reload`] returned on another render
    /// holding the same graph, as that reload made it there.
    ///
    /// Nothing is parsed, validated or diffed, and nothing is built but the
    /// modules it adds or rebuilds. Beside the commit, which compiles the graph as an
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
    /// Make each change once, in the order the planning render made them.
    /// One made twice or out of turn is refused only if the graph shows it;
    /// one that rebuilds a module in place leaves the graph alike, and is
    /// made again.
    ///
    /// When this render's graph is not the one `change` was planned against
    /// (its modules, their types and connections), the two have drifted: it
    /// is refused as
    /// [`ReloadError::Apply`]`(`[`GraphCommandError::TopologyMoved`]`)`
    /// before anything is built, and this render plays on as it was. Its
    /// control writes are made and checked here: one that fails here is
    /// reported failed and its module keeps its value, as on a reload.
    /// Written values are not compared: a value written on this render
    /// alone stays until a write or a reload's own update replaces it.
    pub fn apply_reload(&mut self, mut change: ReloadChange) -> Result<ReloadReport, ReloadError> {
        let graph = self.loaded().map_err(ReloadError::Apply)?.clone();
        self.settle_timed_writes();
        let (mut plan, adoption) = self.take_change(&mut change)?;
        let registry = adoption.registry().unwrap_or(&self.registry).clone();
        let built = self.build(&registry, &plan)?;
        let updates = std::mem::take(&mut plan.control_updates);
        let mut held = None;
        let adopt = |state: &mut RuntimeState| held = Some(adoption.adopt(state));
        let made = self.commit(&graph, &plan, updates, built, adopt)?;
        self.registry = registry;

        let mut report = self.finish(&plan, made, |state| held?.document(state));
        report.unchanged = change.unchanged;
        report.warnings.extend(change.unplaced);
        Ok(report)
    }

    /// Takes the plan out of `change` (see [`Self::accept`]), and what this
    /// render adopts with it.
    fn take_change(
        &self,
        change: &mut ReloadChange,
    ) -> Result<(ReloadPlan, Adoption), ReloadError> {
        let state = self.state.lock().unwrap();
        let (mut plan, patch) = self.accept(change, &state)?;
        let refreshed = std::mem::take(&mut plan.refreshed_configs);
        let dropped = std::mem::take(&mut change.dropped);
        if !change.developments {
            let definitions = state.developments.with_dropped(dropped);
            let adoption = Adoption::Patch {
                held: patch.held(state.document.as_ref(), &plan.control_updates),
                adopted: Adopted::new(None, Some(definitions), None, refreshed),
                patch: Box::new(patch),
                presentation: change.presentation.take(),
            };
            return Ok((plan, adoption));
        }
        // Only a change to the developments reads the whole document.
        let mut document = state.document.clone();
        drop(state);
        patch.apply(&mut document);
        let document = document.expect("a whole patch makes a document");
        let (registry, definitions) = self.redefined(&document, dropped)?;
        let adopted = Adopted::new(
            Some(&registry),
            Some(definitions),
            Some(document),
            refreshed,
        );
        Ok((plan, Adoption::Whole { adopted, registry }))
    }

    /// What `validated` changes of the loaded graph, planned once what the
    /// last renders applied is recorded.
    fn difference(&self, validated: &ValidatedDocument) -> Result<ReloadPlan, ReloadError> {
        self.settle_timed_writes();
        document::plan(&self.running(), validated)
    }

    /// The graph a reload is planned against.
    fn running(&self) -> Running<'_> {
        Running {
            state: &self.state,
            surfaces: &self.control_surfaces,
            governed: false,
        }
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
            let ranges = plan.ranges_of(&spec.id);
            let spec = (spec.id.as_str(), spec.module_type.as_str(), &spec.config);
            GraphChange::build_within(registry, self.sample_rate, spec, &ranges)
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
        built: Built,
        adopt: impl FnOnce(&mut RuntimeState),
    ) -> Result<Made, ReloadError> {
        let warnings = (built.swapped.iter().chain(&built.added))
            .flat_map(|module| module.warnings.iter().cloned())
            .collect();
        let mut control_updates = Vec::new();
        let mirrors = self.mirrors();
        let settle = || self.settle_timed_writes();
        let edit = |change: &mut GraphChange| {
            control_updates = stage_plan(change, plan, built, updates)?;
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

    /// Finishes a reload `made` from `plan`: writes its control updates and
    /// reports it all. A write that fails is among the report's failures,
    /// and the retained document takes back what it held for the control,
    /// read from the document before the reload, which `previous` gives.
    fn finish(
        &self,
        plan: &ReloadPlan,
        made: Made,
        previous: impl FnOnce(&RuntimeState) -> Option<Invention>,
    ) -> ReloadReport {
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
        if !kept.is_empty() {
            let previous = previous(&self.state.lock().unwrap());
            keep_failed(&self.state, kept, previous, true);
        }
        self.follow_up(committed);
        report
    }
}

/// What a render told a change adopts in the same step as its graph.
enum Adoption {
    /// The document patched ahead, for a change to the development
    /// definitions, with those definitions and their registry loaded from it.
    Whole {
        adopted: Adopted,
        registry: Arc<ModuleRegistry>,
    },
    /// The retained document patched in place, as any other change is made.
    Patch {
        adopted: Adopted,
        patch: Box<DocumentPatch>,
        presentation: Option<Box<timed::Presentation>>,
        /// The specs the patch replaces of the modules the change writes.
        held: Vec<ModuleSpec>,
    },
}

/// What an [`Adoption`] replaced: enough to say what the document held for a
/// control whose write fails.
enum Replaced {
    Document(Option<Box<Invention>>),
    /// The specs it held of the modules written, and the file it was read
    /// from, which a relative path in them is relative to.
    Specs(Vec<ModuleSpec>, Option<PathBuf>),
}

impl Adoption {
    /// The registry the change's modules are built from, when it is new.
    fn registry(&self) -> Option<&Arc<ModuleRegistry>> {
        match self {
            Self::Whole { registry, .. } => Some(registry),
            Self::Patch { .. } => None,
        }
    }

    fn adopt(self, state: &mut RuntimeState) -> Replaced {
        match self {
            Self::Whole { adopted, .. } => Replaced::Document(adopted.adopt(state).map(Box::new)),
            Self::Patch {
                adopted,
                patch,
                presentation,
                held,
            } => {
                let source = state.source_path().map(PathBuf::from);
                adopted.adopt(state);
                // Every module's config is the document's now.
                state.written_since.clear();
                timed::patch_document(state, *patch, presentation.as_deref());
                Replaced::Specs(held, source)
            }
        }
    }
}

impl Replaced {
    /// The document before the change that `state` has adopted.
    fn document(self, state: &RuntimeState) -> Option<Invention> {
        match self {
            Self::Document(document) => document.map(|document| *document),
            Self::Specs(held, source_path) => state.document.as_ref().map(|now| Invention {
                source_path,
                ..before(now, held)
            }),
        }
    }
}

/// Makes `plan`'s structural changes in `change`, with the modules `built`
/// for it, and returns `updates`, its control updates, checked against the
/// graph it leaves.
fn stage_plan(
    change: &mut GraphChange,
    plan: &ReloadPlan,
    Built { swapped, added }: Built,
    updates: Vec<ControlUpdate>,
) -> Result<Vec<ControlUpdate>, GraphCommandError> {
    let writes = (updates.iter()).map(|(id, key, value)| (id.as_str(), key.as_str(), value));
    stage(change, plan, swapped, added, writes)?;
    validate_control_updates(change.surfaces(), updates)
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
