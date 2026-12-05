//! A reload on an offline render: a new document applied to the loaded
//! graph as the live engine applies one (see
//! [`RunningInvention::reload`](crate::RunningInvention::reload)), from the
//! same plan, so unchanged modules keep their phase and state and the
//! render goes on from where it was.
//!
//! The steps are the live reload's: validate the document, plan the
//! difference against the graph ([`document::plan`]), build the modules it
//! adds or rebuilds, then make the change in one commit that adopts the
//! document, its definitions and registry in the same step (see
//! [`edit_offline_adopting`]), and write the plan's control updates.
//! Anything refused before the commit changes nothing.

use super::RenderEngine;
use crate::invention::publish::{edit_offline_adopting, BuiltModule, Committed, GraphChange};
use crate::invention::reload::commit::{
    keep_failed, planned_report, stage, validate_control_updates, write_updates, Adopted,
};
use crate::invention::reload::document::{self, Running, ValidatedDocument};
use crate::invention::reload::ReloadPlan;
use crate::invention::runtime::GraphCommandError;
use crate::invention::state::RuntimeState;
use crate::{ControlValue, Invention, ModuleRegistry, ModuleSpec, ReloadError, ReloadReport};
use std::sync::Arc;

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
    /// renders.
    pub fn reload(&mut self, invention: Invention) -> Result<ReloadReport, ReloadError> {
        let graph = self.loaded().map_err(ReloadError::Apply)?.clone();
        // A render's loads build from the built-in types.
        let validated =
            document::validate(invention, self.sample_rate, &ModuleRegistry::default())?;
        // What the last renders applied is recorded before the plan reads it.
        self.settle_timed_writes();
        let running = Running {
            state: &self.state,
            surfaces: &self.control_surfaces,
            governed: false,
        };
        let mut plan = document::plan(&running, &validated)?;
        let built = self.build(&validated.registry, &plan)?;
        let refreshed = std::mem::take(&mut plan.refreshed_configs);
        let ValidatedDocument {
            document,
            registry,
            definitions,
            unplaced,
            ..
        } = validated;
        // Adopted in the same step as the change, as the live reload adopts
        // its document: no edit commits between the two.
        let adopted = Adopted::new(
            Some(&registry),
            Some(definitions),
            Some(document),
            refreshed,
        );
        let mut previous = None;
        let adopt = |state: &mut RuntimeState| previous = adopted.adopt(state);
        let (committed, control_updates, warnings) = self.commit(&graph, &plan, built, adopt)?;
        self.registry = registry;

        let mut report = planned_report(&plan, &control_updates, warnings);
        let kept = self.write(control_updates, &committed, &mut report);
        keep_failed(&self.state, kept, previous, true);
        self.follow_up(committed);
        report.warnings.extend(unplaced);
        Ok(report)
    }

    /// The modules `plan` rebuilds and adds, built from `registry` before
    /// the graph's lock, as a batch's modules are.
    fn build(
        &self,
        registry: &ModuleRegistry,
        plan: &ReloadPlan,
    ) -> Result<(Vec<BuiltModule>, Vec<BuiltModule>), ReloadError> {
        let build = |spec: &ModuleSpec| {
            let (id, kind, config) = (&spec.id, &spec.module_type, &spec.config);
            GraphChange::build(registry, self.sample_rate, id, kind, config)
        };
        let built = |specs: &[ModuleSpec]| specs.iter().map(build).collect::<Result<Vec<_>, _>>();
        let swapped = built(&plan.swapped).map_err(ReloadError::Apply)?;
        let added = built(&plan.added).map_err(ReloadError::Apply)?;
        Ok((swapped, added))
    }

    /// Makes `plan` with the modules `built` for it in one commit that
    /// calls `adopt` in the same step. Returns the commit, the control
    /// updates checked against the graph it leaves, and the builds'
    /// warnings.
    #[allow(clippy::type_complexity)]
    fn commit(
        &self,
        graph: &Arc<std::sync::Mutex<crate::invention::graph::SignalGraph>>,
        plan: &ReloadPlan,
        (swapped, added): (Vec<BuiltModule>, Vec<BuiltModule>),
        adopt: impl FnOnce(&mut RuntimeState),
    ) -> Result<(Committed, Vec<(String, String, ControlValue)>, Vec<String>), ReloadError> {
        let warnings = (swapped.iter().chain(&added))
            .flat_map(|module| module.warnings.iter().cloned())
            .collect();
        let updates = plan.control_updates.clone();
        let mut control_updates = Vec::new();
        let mirrors = (&self.control_surfaces, &*self.module_ports, &*self.state);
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
        Ok((committed, control_updates, warnings))
    }

    /// Writes a committed reload's `control_updates`, moving each that
    /// fails to `report`'s failures; returns them with the value each
    /// module keeps, for [`keep_failed`].
    fn write(
        &self,
        control_updates: Vec<(String, String, ControlValue)>,
        committed: &Committed,
        report: &mut ReloadReport,
    ) -> Vec<(String, String, ControlValue)> {
        let snapshot = self.snapshot();
        let read = |module_id: &str, key: &str| {
            let surfaces = self.control_surfaces.lock().unwrap();
            let surface = (surfaces.get(module_id))
                .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?;
            surface
                .get_control(key)
                .map_err(GraphCommandError::ControlError)
        };
        write_updates(
            &snapshot,
            &read,
            control_updates,
            &committed.contested,
            report,
        )
    }
}
