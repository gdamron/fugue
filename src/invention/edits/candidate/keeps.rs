//! A `swap_module` that changes only a playing instance's voice count keeps
//! the batch's earlier writes to it: the instance it builds takes over the
//! one running (see `crate::invention::development::carry`), so what the
//! batch wrote to that one still plays.

use super::{Candidate, EditFacts};

impl<F: EditFacts> Candidate<'_, F> {
    /// Whether swapping module `id` to `module_type` with `config` changes
    /// only its voice count, apart from the keys this batch wrote to it
    /// before: then those writes are kept, made on the instance as on one
    /// the batch keeps. Only a module running when the batch began, not
    /// swapped or removed since, has an instance to take over.
    pub(super) fn keeps_writes(
        &self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> bool {
        if !self.original.contains(id) || self.removed_originals.contains(id) {
            return false;
        }
        let Some(spec) = self.document.modules.iter().find(|spec| spec.id == id) else {
            return false;
        };
        if spec.module_type != module_type {
            return false;
        }
        let written: Vec<&str> = (self.control_writes.iter())
            .filter(|candidate| candidate.write.module_id == id)
            .map(|candidate| candidate.write.key.as_str())
            .collect();
        let keys = self.facts.config_keys(module_type);
        let kind = |key: &str| keys.iter().find(|k| k.key == key).map(|k| k.kind);
        crate::invention::reload::count_only_apart_from(&spec.config, config, &written, &kind)
    }
}
