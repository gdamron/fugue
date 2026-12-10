//! Applying one edit at a time to the candidate document.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::refusals::{
    already_connected, duplicate_module, no_input_port, no_output_port, not_connected,
    refused_config, unknown_module, unknown_module_type, Refusal,
};
use super::{CandidateWrite, EditFacts, EditedCandidate, ModuleFacts};
use crate::invention::format::{Connection, Invention};
use crate::invention::layout::Position;
use crate::invention::names::PresentationChanges;
use crate::invention::orchestration::ModulePorts;
use crate::invention::publish::{edge, kept_by_swap};
use crate::invention::write_rule::{
    as_offered, fits_kind, hold, setter_refused, unknown_control, wrong_kind,
};
use crate::invention::{audio_assets, authored_document};
use crate::rpc::{
    non_finite_refusal, ControlWrite, EditFailureReason, StructuralEdit, SwappedModule,
};
use crate::traits::exact_number;
use crate::{ControlKind, ControlValue, RuntimeConnectionInfo};

mod keeps;

type Applied = Result<(), Refusal>;

pub(super) struct Candidate<'f, F> {
    document: Invention,
    facts: &'f mut F,
    /// Facts for modules this batch added, which the runtime does not know.
    added: HashMap<String, ModuleFacts>,
    /// The controls a running module lists after this batch's writes to it
    /// so far, when a write changed them (a count that adds degrees, say).
    controls_now: HashMap<String, BTreeMap<String, ControlKind>>,
    control_writes: Vec<CandidateWrite>,
    named_modules: BTreeSet<String>,
    /// Ids in the document the batch started from.
    original: BTreeSet<String>,
    /// Each of their configs as the batch found it.
    original_configs: HashMap<String, serde_json::Value>,
    /// Ids from `original` that an edit removed or swapped.
    removed_originals: BTreeSet<String>,
    presentation: PresentationChanges,
    swaps: Vec<SwappedModule>,
}

impl<'f, F: EditFacts> Candidate<'f, F> {
    pub(super) fn new(document: Invention, facts: &'f mut F) -> Self {
        let original = document
            .modules
            .iter()
            .map(|spec| spec.id.clone())
            .collect();
        let original_configs = (document.modules.iter())
            .map(|spec| (spec.id.clone(), spec.config.clone()))
            .collect();
        Self {
            original_configs,
            document,
            facts,
            added: HashMap::new(),
            controls_now: HashMap::new(),
            control_writes: Vec::new(),
            named_modules: BTreeSet::new(),
            original,
            removed_originals: BTreeSet::new(),
            presentation: PresentationChanges::default(),
            swaps: Vec::new(),
        }
    }

    pub(super) fn finish(self) -> EditedCandidate {
        let replaced = self
            .removed_originals
            .into_iter()
            .filter(|id| self.document.modules.iter().any(|spec| &spec.id == id))
            .collect();
        EditedCandidate {
            document: self.document,
            control_writes: self.control_writes,
            named_modules: self.named_modules,
            replaced,
            presentation: self.presentation,
            swaps: self.swaps,
        }
    }

    /// Applies `edit`, the batch's edit at `index`.
    pub(super) fn apply(&mut self, index: usize, edit: &StructuralEdit) -> Applied {
        match edit {
            StructuralEdit::AddModule {
                id,
                module_type,
                config,
                name,
            } => self.add_module(id, module_type, config, name.as_deref()),
            StructuralEdit::RemoveModule { id } => self.remove_module(id),
            StructuralEdit::SwapModule {
                id,
                module_type,
                config,
            } => self.swap_module(index, id, module_type, config),
            StructuralEdit::Connect {
                from,
                from_port,
                to,
                to_port,
            } => self.connect(from, from_port, to, to_port),
            StructuralEdit::Disconnect {
                from,
                from_port,
                to,
                to_port,
            } => self.disconnect(from, from_port, to, to_port),
            StructuralEdit::SetControl {
                module_id,
                key,
                value,
            } => self.set_control(index, module_id, key, value),
            StructuralEdit::MoveModules { positions, .. } => self.move_modules(positions),
            StructuralEdit::NameModules { names } => self.name_modules(names),
        }
    }

    /// Names each module as `names` says, in the document only. Like a
    /// move, it touches no running module.
    fn name_modules(&mut self, names: &BTreeMap<String, Option<String>>) -> Applied {
        if let Some(id) = names.keys().find(|id| !self.exists(id)) {
            return Err(unknown_module(id));
        }
        for (id, name) in names {
            authored_document::name_module(&mut self.document, id, name.clone());
            self.presentation.names.push((id.clone(), name.clone()));
        }
        Ok(())
    }

    /// Places each module where `positions` says, in the document only.
    /// The ids are not named modules: a move touches no running module, so
    /// the commit's guard keeps refusing any graph change they would make.
    fn move_modules(&mut self, positions: &BTreeMap<String, Option<Position>>) -> Applied {
        if let Some(id) = positions.keys().find(|id| !self.exists(id)) {
            return Err(unknown_module(id));
        }
        for (id, position) in positions {
            authored_document::place_module(&mut self.document, id, *position);
            self.presentation.layout.push((id.clone(), *position));
        }
        Ok(())
    }

    fn add_module(
        &mut self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
        name: Option<&str>,
    ) -> Applied {
        self.named_modules.insert(id.to_string());
        if self.exists(id) {
            return Err(duplicate_module(id));
        }
        if !self.facts.has_type(module_type) {
            return Err(unknown_module_type(module_type));
        }
        let facts = self
            .facts
            .describe(id, module_type, config)
            .map_err(|error| refused_config(id, module_type, &error))?;
        authored_document::upsert_module(&mut self.document, id, module_type, config);
        let name = name.map(str::to_string);
        authored_document::name_module(&mut self.document, id, name.clone());
        self.presentation.names.push((id.to_string(), name));
        self.added.insert(id.to_string(), facts);
        Ok(())
    }

    fn remove_module(&mut self, id: &str) -> Applied {
        self.named_modules.insert(id.to_string());
        if !self.exists(id) {
            return Err(unknown_module(id));
        }
        authored_document::remove_module(&mut self.document, id);
        self.presentation.layout.push((id.to_string(), None));
        self.presentation.names.push((id.to_string(), None));
        if self.original.contains(id) {
            self.removed_originals.insert(id.to_string());
        }
        // As the runtime does, a removed module takes its connections with it.
        self.document
            .connections
            .retain(|conn| conn.from != id && conn.to != id);
        self.controls_now.remove(id);
        if self.added.remove(id).is_some() {
            self.facts.forget(id);
        }
        // A write aimed at the instance being removed goes with it.
        self.control_writes
            .retain(|candidate| candidate.write.module_id != id);
        Ok(())
    }

    /// Replaces module `id` with a fresh one of `module_type`, keeping its
    /// id, name and position, and each connection the new type has the
    /// port for (see [`kept_by_swap`]). The writes made to the instance it
    /// replaces go with that instance, as for `remove_module`, unless the
    /// swap changes only its voice count (see [`Self::keeps_writes`]).
    fn swap_module(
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
        authored_document::upsert_module(&mut self.document, id, module_type, config);
        if self.original.contains(id) {
            self.removed_originals.insert(id.to_string());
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

    fn connect(&mut self, from: &str, from_port: &str, to: &str, to_port: &str) -> Applied {
        self.name_endpoints(from, to);
        let source = self.module_facts(from)?;
        if !source.outputs.iter().any(|port| port == from_port) {
            return Err(no_output_port(from, from_port, &source.outputs));
        }
        let dest = self.module_facts(to)?;
        if !dest.inputs.iter().any(|port| port == to_port) {
            return Err(no_input_port(to, to_port, &dest.inputs));
        }
        if self
            .document
            .connections
            .iter()
            .any(|conn| same_connection(conn, from, from_port, to, to_port))
        {
            return Err(already_connected(from, from_port, to, to_port));
        }
        self.document.connections.push(Connection {
            from: from.to_string(),
            from_port: Some(from_port.to_string()),
            to: to.to_string(),
            to_port: Some(to_port.to_string()),
        });
        Ok(())
    }

    fn disconnect(&mut self, from: &str, from_port: &str, to: &str, to_port: &str) -> Applied {
        self.name_endpoints(from, to);
        for id in [from, to] {
            if !self.exists(id) {
                return Err(unknown_module(id));
            }
        }
        let before = self.document.connections.len();
        self.document
            .connections
            .retain(|conn| !same_connection(conn, from, from_port, to, to_port));
        if self.document.connections.len() == before {
            return Err(not_connected(from, from_port, to, to_port));
        }
        Ok(())
    }

    fn set_control(
        &mut self,
        index: usize,
        module_id: &str,
        key: &str,
        value: &ControlValue,
    ) -> Applied {
        self.named_modules.insert(module_id.to_string());
        // A running module's writes are checked as authored, from its first.
        if self.exists(module_id)
            && !self.added.contains_key(module_id)
            && !self.controls_now.contains_key(module_id)
        {
            if let Some(controls) = self.facts.authored_controls(module_id) {
                self.controls_now.insert(module_id.to_string(), controls);
            }
        }
        let facts = self.module_facts(module_id)?;
        // A part of another control (a cell of a bank) is written, and
        // authored, as the whole it makes.
        let whole = match self.facts.whole_write(module_id, key, value) {
            Some(Ok(whole)) => Some(whole),
            Some(Err(reason)) => {
                return Err(Refusal(
                    EditFailureReason::InvalidControlValue,
                    setter_refused(module_id, key, &reason),
                ))
            }
            None => None,
        };
        let (key, value) = match &whole {
            Some((key, value)) => (key.as_str(), value),
            None => (key, value),
        };
        let Some(kind) = facts.controls.get(key) else {
            let keys: Vec<String> = facts.controls.keys().cloned().collect();
            return Err(Refusal(
                EditFailureReason::UnknownControl,
                unknown_control(module_id, key, &keys),
            ));
        };
        // The same coercion a standalone authored write applies: number
        // text an f32 misreads stays text for a whole-number control, whose
        // module reads it exactly when the write is made below.
        let exact = exact_number::keeps_text(value) && self.facts.is_whole(module_id, key);
        let applied = match exact {
            true => value.clone(),
            false => value.clone().coerced_to(kind),
        };
        if !exact && !fits_kind(&applied, kind) {
            return Err(Refusal(
                EditFailureReason::InvalidControlValue,
                wrong_kind(module_id, key, kind, value),
            ));
        }
        // Only a number control can hold a number once the value fits its
        // kind. A NaN or infinity (a wire number too large for an f32, or
        // text such as "inf") is refused as `check_edit_batch` refuses it.
        if let Some(message) = non_finite_refusal(module_id, key, &applied) {
            return Err(Refusal(EditFailureReason::InvalidControlValue, message));
        }
        if let Some(message) = (self.document.modules.iter())
            .find(|spec| spec.id == module_id)
            .and_then(|spec| crate::modules::agent::unauthorable(spec, key))
        {
            return Err(Refusal(EditFailureReason::InvalidControlValue, message));
        }
        // Made on the module as the batch has it so far, so a value its
        // setter refuses at this point is refused here, and the edits after
        // this one see the controls it adds or removes.
        // A relative asset path loads against the invention's directory,
        // as a standalone write's does; the document keeps it as written.
        let source_path = self.document.source_path.as_deref();
        let module_type = (self.document.modules.iter())
            .find(|spec| spec.id == module_id)
            .map(|spec| spec.module_type.as_str());
        let asset = module_type.map_or_else(
            || audio_assets::is_asset_control(key),
            |module_type| self.facts.names_audio(module_type, key),
        );
        let load = audio_assets::resolve_asset_write(source_path, (key, asset), &applied).map_err(
            |refusal| {
                Refusal(
                    EditFailureReason::InvalidControlValue,
                    format!("control '{module_id}.{key}': {refusal}"),
                )
            },
        )?;
        let modules: Vec<&str> = self
            .document
            .modules
            .iter()
            .map(|spec| spec.id.as_str())
            .collect();
        let controls = self
            .facts
            .write_control(module_id, key, &load, &modules)
            .map_err(|reason| {
                Refusal(
                    EditFailureReason::InvalidControlValue,
                    setter_refused(module_id, key, &reason),
                )
            })?;
        // Once the module's rules take it, held as a front door's write is
        // (see `write_rule`): a number outside the range its control holds
        // is set to the nearer limit, and a choice spelled as its option is.
        let (applied, clamped) = match kind {
            ControlKind::Number { .. } => hold(applied, self.facts.held_range(module_id, key)),
            ControlKind::String {
                options: Some(options),
                ..
            } => (as_offered(applied, options), false),
            _ => (applied, false),
        };
        if let Some(controls) = controls {
            match self.added.get_mut(module_id) {
                Some(facts) => facts.controls = controls,
                None => {
                    self.controls_now.insert(module_id.to_string(), controls);
                }
            }
        }
        // An event fires as the batch commits; it holds no state for the
        // document to author.
        let event = self.facts.is_event(module_id, key);
        if !event {
            let facts = &self.facts;
            let keys = |type_id: &str| facts.config_keys(type_id);
            authored_document::write_control(&mut self.document, module_id, key, &applied, keys);
        }
        self.control_writes.push(CandidateWrite {
            edit_index: index,
            write: ControlWrite::new(module_id, key, applied),
            asset,
            event,
            clamped,
        });
        Ok(())
    }

    fn name_endpoints(&mut self, from: &str, to: &str) {
        self.named_modules.insert(from.to_string());
        self.named_modules.insert(to.to_string());
    }

    fn exists(&self, id: &str) -> bool {
        self.document.modules.iter().any(|spec| spec.id == id)
    }

    /// Facts for a module that exists at this point in the batch.
    fn module_facts(&self, id: &str) -> Result<ModuleFacts, Refusal> {
        if !self.exists(id) {
            return Err(unknown_module(id));
        }
        if let Some(facts) = self.added.get(id) {
            return Ok(facts.clone());
        }
        let mut facts = self.facts.module(id).ok_or_else(|| {
            Refusal(
                EditFailureReason::UnknownModule,
                format!("module '{id}' is in the document but is not running"),
            )
        })?;
        if let Some(controls) = self.controls_now.get(id) {
            facts.controls = controls.clone();
        }
        Ok(facts)
    }
}

/// Matches the way the retained document spells a connection: a missing
/// port name is the empty port, as `RuntimeState::document` writes it.
fn same_connection(
    conn: &Connection,
    from: &str,
    from_port: &str,
    to: &str,
    to_port: &str,
) -> bool {
    conn.from == from
        && conn.to == to
        && conn.from_port.as_deref().unwrap_or("") == from_port
        && conn.to_port.as_deref().unwrap_or("") == to_port
}
