//! Whether a swap is a count-only change of the running module it replaces
//! (see `crate::invention::reload::count_only`), for the edits that swap a
//! module without a reload's plan: `swap_module`, timed or not, and an
//! offline render's edit batch.

use super::{BuiltModule, LiveGraph};
use crate::invention::state::RuntimeModuleInfo;
use crate::ModuleRegistry;

/// Whether `module`, built against `registry` to replace `running`, the
/// module running under its id, changes its voice count alone: same type,
/// and a config that differs from the running one's only in `voice_count`.
/// Such a swap takes over the running instance (see
/// [`super::GraphChange::upsert_carried`]).
pub(crate) fn count_only_swap(
    registry: &ModuleRegistry,
    running: Option<&RuntimeModuleInfo>,
    module: &BuiltModule,
) -> bool {
    let Some(running) = running else {
        return false;
    };
    if running.module_type != module.info.module_type {
        return false;
    }
    let keys = registry.config_keys(&running.module_type);
    let kind = |key: &str| keys.iter().find(|k| k.key == key).map(|k| k.kind);
    crate::invention::reload::count_only(&running.config, &module.info.config, &kind)
}

impl LiveGraph {
    /// [`count_only_swap`] of `module` against module `id` as the runtime
    /// records it now. Control thread, under the publisher, so no other
    /// change lands between the decision and the change that acts on it.
    pub(super) fn count_only_swap(
        &self,
        registry: &ModuleRegistry,
        id: &str,
        module: &BuiltModule,
    ) -> bool {
        let state = self.state.lock().unwrap();
        count_only_swap(registry, state.modules.get(id), module)
    }
}
