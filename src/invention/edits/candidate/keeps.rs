//! A `swap_module` that changes only a playing instance's voice count keeps
//! the batch's earlier writes to it: the instance it builds takes over the
//! one running (see `crate::invention::development::carry`), so what the
//! batch wrote to that one still plays.

use super::{Candidate, EditFacts};

impl<F: EditFacts> Candidate<'_, F> {
    /// Whether swapping module `id` to `module_type` with `config` changes
    /// only its voice count from the config it had as the batch began: then
    /// the batch's earlier writes to it are kept, made on the instance as on
    /// one the batch keeps. Only a module running when the batch began, not
    /// swapped or removed since, has an instance to take over; a swap that
    /// states any other value of its own rebuilds it fresh, its writes gone.
    pub(super) fn keeps_writes(
        &self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> bool {
        if !self.original.contains(id) || self.removed_originals.contains(id) {
            return false;
        }
        let spec = self.document.modules.iter().find(|spec| spec.id == id);
        let Some(original) = self
            .original_configs
            .get(id)
            .filter(|_| spec.is_some_and(|spec| spec.module_type == module_type))
        else {
            return false;
        };
        let keys = self.facts.config_keys(module_type);
        let kind = |key: &str| keys.iter().find(|k| k.key == key).map(|k| k.kind);
        crate::invention::reload::count_only(original, config, &kind)
    }
}
