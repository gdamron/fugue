//! A reload under a lockfile that governs package resolution (see
//! [`crate::pkg::lock`]).

use super::{ReloadPlan, ReloadPolicy, ValidatedDocument};
use crate::pkg::lock::{changes_policy, govern, govern_here, Governance};

/// A candidate's lock: it governs preparation on this thread, and the
/// session once the commit succeeds.
pub(super) struct Candidate(pub(super) Governance);

impl ReloadPolicy for Candidate {
    fn prepare<T>(&self, body: impl FnOnce() -> T) -> T {
        govern_here(self.0.clone(), body)
    }

    fn adopt(&self) {
        govern(self.0.clone());
    }
}

/// Module types that load package content (samples, and a slicer's
/// sidecar) as they build or as their controls are written.
const PACKAGE_LOADERS: [&str; 4] = [
    "sample_player",
    "sample_kit",
    "sample_instrument",
    "sample_slicer",
];

/// What makes a development instance hold package content: the
/// [`PACKAGE_LOADERS`], and a WASM module, which keeps the component its
/// module package held as it was built (the lockfile does not verify that,
/// so a top-level one is not rebuilt, but a development instance was before
/// it was told apart from one that loads nothing).
pub(super) const DEVELOPMENT_LOADERS: [&str; 5] = [
    "sample_player",
    "sample_kit",
    "sample_instrument",
    "sample_slicer",
    "wasm_module",
];

/// Under another policy than the graph was built under (`built_under`:
/// another lockfile or none), a module that may hold package content is
/// rebuilt rather than kept: what it holds was loaded under that policy, and
/// never verified against the candidate's. That is a package loader, an
/// agent naming a definition, or an
/// instance of a development that may hold what one loads or a `$asset`
/// expands (`LoadedDevelopments::holding_packages`): an alias passes a
/// package ref to a loader unchanged, so its config does not change with the
/// policy. Everything else keeps playing, development instances that load
/// nothing included: their definitions were read again under the
/// candidate's lock, and an unchanged one built what is running. Runs as a
/// timed or untimed reload plans, under the candidate's lock
/// ([`govern_here`]).
pub(super) fn rebuild_under_another_policy(
    plan: &mut ReloadPlan,
    validated: &ValidatedDocument,
    built_under: &Governance,
) {
    if !changes_policy(built_under) {
        return;
    }
    let holding = validated
        .definitions
        .loaded
        .holding_packages(&DEVELOPMENT_LOADERS);
    // An agent that names a definition holds the prompt its packages
    // composed.
    let holds_packages = |spec: &crate::ModuleSpec| {
        let module_type = spec.module_type.as_str();
        PACKAGE_LOADERS.contains(&module_type)
            || holding.contains(module_type)
            || crate::modules::agent::names_definition(module_type, &spec.config)
    };
    let rebuilt: Vec<_> = (validated.resolved.modules.iter())
        .filter(|spec| plan.unchanged.contains(&spec.id) && holds_packages(spec))
        .cloned()
        .collect();
    let is_rebuilt = |id: &String| rebuilt.iter().any(|spec| spec.id == *id);
    plan.unchanged.retain(|id| !is_rebuilt(id));
    plan.control_updates.retain(|(id, ..)| !is_rebuilt(id));
    plan.refreshed_configs.retain(|(id, _)| !is_rebuilt(id));
    // A count change or a rebuild of an instance holding packages takes
    // nothing over: its running modules hold what the previous policy
    // loaded.
    let holding_ids: Vec<String> = (validated.resolved.modules.iter())
        .filter(|spec| holds_packages(spec))
        .map(|spec| spec.id.clone())
        .collect();
    plan.carried.retain(|id| !holding_ids.contains(id));
    plan.kept.retain(|id| !holding_ids.contains(id));
    plan.swapped.extend(rebuilt);
}
