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
/// sidecar) as they build or as their controls are written. A test holds
/// this to the modules that use `sample_loading`.
const PACKAGE_LOADERS: [&str; 4] = [
    "sample_player",
    "sample_kit",
    "sample_instrument",
    "sample_slicer",
];

/// Whether a module of type `module_type` inside a development makes its
/// instance hold package content: one of the [`PACKAGE_LOADERS`], or a WASM
/// module, which keeps the component its module package held as it was
/// built. (A top-level WASM module is kept: the lockfile does not verify its
/// component.)
pub(super) fn loads_in_development(module_type: &str) -> bool {
    PACKAGE_LOADERS.contains(&module_type) || module_type == "wasm_module"
}

/// Under another policy than the graph was built under (`built_under`:
/// another lockfile or none), a module that may hold package content is
/// rebuilt rather than kept: what it holds was loaded under that policy, and
/// never verified against the candidate's. That is a package loader, an
/// agent naming a definition, or an instance of a development that may hold
/// what one loads or a `$asset` expands
/// (`LoadedDevelopments::holding_packages`): an alias passes a package ref
/// to a loader unchanged, so its config does not change with the policy.
/// Everything else keeps playing, development instances that load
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
        .holding_packages(loads_in_development);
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
    // A count change or a rebuild of an instance holding packages takes
    // nothing over: its running modules hold what the previous policy
    // loaded.
    let holding_ids: Vec<String> = (validated.resolved.modules.iter())
        .filter(|spec| holds_packages(spec))
        .map(|spec| spec.id.clone())
        .collect();
    plan.carried.retain(|id| !holding_ids.contains(id));
    plan.kept.retain(|id| !holding_ids.contains(id));
    for spec in rebuilt {
        plan.rebuild(spec);
    }
}
