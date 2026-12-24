//! A `swap_module` edit: a fresh module in place of one the batch found,
//! carried only when the swap changes its voice count alone.

use super::{Applied, Candidate};
use crate::invention::authored_document;
use crate::invention::edits::refusals::{refused_config, unknown_module, unknown_module_type};
use crate::invention::edits::EditFacts;
use crate::invention::orchestration::ModulePorts;
use crate::invention::publish::{edge, kept_by_swap};
use crate::rpc::SwappedModule;
use crate::RuntimeConnectionInfo;

impl<F: EditFacts> Candidate<'_, F> {
    /// Replaces module `id` with a fresh one of `module_type`, keeping its
    /// id, name and position, and each connection the new type has the
    /// port for (see [`kept_by_swap`]). The writes made to the instance it
    /// replaces go with that instance, as for `remove_module`, unless the
    /// swap changes only its voice count (see [`Self::keeps_writes`]).
    pub(super) fn swap_module(
        &mut self,
        index: usize,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Applied {
        self.named_modules.insert(id.to_string());
        if !self.exists(id) {
            return Err(unknown_module(id));
        }
        if !self.facts.has_type(module_type) {
            return Err(unknown_module_type(module_type));
        }
        let keeps_writes = self.keeps_writes(id, module_type, config);
        // Nothing kept for the instance replaced is checked against again.
        self.facts.forget(id);
        let facts = self
            .facts
            .describe(id, module_type, config)
            .map_err(|error| refused_config(id, module_type, &error))?;
        let ports = ModulePorts {
            inputs: facts.inputs.clone(),
            outputs: facts.outputs.clone(),
        };
        let mut removed = Vec::new();
        self.document.connections.retain(|conn| {
            let port = |port: &Option<String>| port.clone().unwrap_or_default();
            let (from_port, to_port) = (port(&conn.from_port), port(&conn.to_port));
            let wire = edge(&conn.from, &from_port, &conn.to, &to_port);
            let kept = kept_by_swap(id, &ports, &wire);
            if !kept {
                removed.push(RuntimeConnectionInfo {
                    from: conn.from.clone(),
                    from_port,
                    to: conn.to.clone(),
                    to_port,
                });
            }
            kept
        });
        // The other end of each connection removed is changed too.
        for conn in &removed {
            self.name_endpoints(&conn.from, &conn.to);
        }
        let has = |key: &str| facts.controls.contains_key(key);
        authored_document::upsert_module(&mut self.document, id, module_type, config, has);
        if self.original.contains(id) {
            self.removed_originals.insert(id.to_string());
        }
        // Checked before the swap was recorded as removing the original, so
        // a second swap, or one after a remove and add, carries nothing.
        if keeps_writes {
            self.carries.insert(id.to_string());
        } else {
            self.carries.remove(id);
        }
        self.controls_now.remove(id);
        self.added.insert(id.to_string(), facts);
        if !keeps_writes {
            self.control_writes
                .retain(|candidate| candidate.write.module_id != id);
        }
        self.swaps.push(SwappedModule {
            edit_index: index,
            module_id: id.to_string(),
            connections_removed: removed,
        });
        Ok(())
    }

    /// Whether swapping module `id` to `module_type` with `config` changes
    /// only its voice count from the config it had as the batch began: then
    /// the batch's earlier writes to it are kept, made on the instance as on
    /// one the batch keeps. Only a module running when the batch began, not
    /// swapped or removed since, has an instance to take over; a swap that
    /// states any other value of its own rebuilds it fresh, its writes gone.
    /// The instance built takes over the one running (see
    /// `crate::invention::development::carry`).
    fn keeps_writes(&self, id: &str, module_type: &str, config: &serde_json::Value) -> bool {
        if !self.original.contains(id) || self.removed_originals.contains(id) {
            return false;
        }
        let spec = self.spec(id);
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
