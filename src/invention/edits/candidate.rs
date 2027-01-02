//! Applying one edit at a time to the candidate document.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::checks::{check_connect, check_disconnect, check_exists, check_new, EditedGraph};
use super::refusals::{
    invalid_value, refused_config, unknown_module, unknown_module_type, Refusal,
};
use super::{CandidateWrite, EditFacts, EditedCandidate, ModuleFacts};
use crate::invention::format::{Connection, Invention, ModuleSpec};
use crate::invention::layout::Position;
use crate::invention::names::PresentationChanges;
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::state::RuntimeConnectionInfo;
use crate::invention::write_rule::{
    as_offered, fits_kind, hold, setter_refused, unknown_control, wrong_kind,
};
use crate::invention::{audio_assets, authored_document};
use crate::rpc::{
    non_finite_refusal, ControlWrite, EditFailureReason, StructuralEdit, SwappedModule,
};
use crate::traits::exact_number;
use crate::{ControlKind, ControlValue};

mod swap;

type Applied = Result<(), Refusal>;

/// The document a batch is making, with what its later edits are checked
/// against.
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
    /// See [`EditedCandidate::dropped_connections`].
    dropped_connections: Vec<RuntimeConnectionInfo>,
    /// Ids in the document the batch started from.
    original: BTreeSet<String>,
    /// The configs, as the batch found them, of those a `swap_module` in
    /// the batch names: only a swap reads them (see `keeps_writes`), so a
    /// batch without one copies none.
    original_configs: HashMap<String, serde_json::Value>,
    /// Ids from `original` that an edit removed or swapped.
    removed_originals: BTreeSet<String>,
    /// Ids from `original` whose only edit so far that builds or removes
    /// them is one `swap_module` changing their voice count alone.
    carries: BTreeSet<String>,
    presentation: PresentationChanges,
    swaps: Vec<SwappedModule>,
}

impl<'f, F: EditFacts> Candidate<'f, F> {
    /// The candidate for `edits` on `document`, before any is applied.
    pub(super) fn new(document: Invention, edits: &[StructuralEdit], facts: &'f mut F) -> Self {
        let original = document
            .modules
            .iter()
            .map(|spec| spec.id.clone())
            .collect();
        let swapped = |id: &str| {
            (edits.iter()).any(
                |edit| matches!(edit, StructuralEdit::SwapModule { id: swap, .. } if swap == id),
            )
        };
        let original_configs = (document.modules.iter())
            .filter(|spec| swapped(&spec.id))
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
            dropped_connections: Vec::new(),
            original,
            removed_originals: BTreeSet::new(),
            carries: BTreeSet::new(),
            presentation: PresentationChanges::default(),
            swaps: Vec::new(),
        }
    }

    /// The candidate with every edit applied so far.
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
            dropped_connections: self.dropped_connections,
            replaced,
            carries: self.carries,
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
        name_modules(&mut self.document, names)?;
        let named = names.iter().map(|(id, name)| (id.clone(), name.clone()));
        self.presentation.names.extend(named);
        Ok(())
    }

    /// Places each module where `positions` says, in the document only.
    /// The ids are not named modules: a move touches no running module, so
    /// the commit's guard keeps refusing any graph change they would make.
    fn move_modules(&mut self, positions: &BTreeMap<String, Option<Position>>) -> Applied {
        move_modules(&mut self.document, positions)?;
        let placed = positions.iter().map(|(id, at)| (id.clone(), *at));
        self.presentation.layout.extend(placed);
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
        check_new(self, id)?;
        if !self.facts.has_type(module_type) {
            return Err(unknown_module_type(module_type));
        }
        let facts = self
            .facts
            .describe(id, module_type, config, &[])
            .map_err(|error| refused_config(id, module_type, &error))?;
        let has = |key: &str| facts.controls.contains_key(key);
        authored_document::upsert_module(&mut self.document, id, module_type, config, has);
        let name = name.map(str::to_string);
        authored_document::name_module(&mut self.document, id, name.clone());
        self.presentation.names.push((id.to_string(), name));
        self.added.insert(id.to_string(), facts);
        Ok(())
    }

    fn remove_module(&mut self, id: &str) -> Applied {
        self.named_modules.insert(id.to_string());
        check_exists(self, id)?;
        authored_document::remove_module(&mut self.document, id);
        self.presentation.layout.push((id.to_string(), None));
        self.presentation.names.push((id.to_string(), None));
        if self.original.contains(id) {
            self.removed_originals.insert(id.to_string());
        }
        self.carries.remove(id);
        // As the runtime does, a removed module takes its connections with it.
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.document.connections)
            .into_iter()
            .partition(|conn| conn.from == id || conn.to == id);
        self.document.connections = kept;
        self.dropped_connections
            .extend(gone.iter().map(RuntimeConnectionInfo::from_connection));
        self.controls_now.remove(id);
        if self.added.remove(id).is_some() {
            self.facts.forget(id);
        }
        // A write aimed at the instance being removed goes with it.
        self.control_writes
            .retain(|candidate| candidate.write.module_id != id);
        Ok(())
    }

    fn connect(&mut self, from: &str, from_port: &str, to: &str, to_port: &str) -> Applied {
        self.name_endpoints(from, to);
        check_connect(self, (from, from_port), (to, to_port))?;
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
        check_disconnect(self, (from, from_port), (to, to_port))?;
        self.document
            .connections
            .retain(|conn| !same_connection(conn, (from, from_port), (to, to_port)));
        Ok(())
    }

    /// Writes `value` to control `key` of module `module_id`: checked and
    /// made on the module as the batch has it so far, so the edits after
    /// this one see the controls it adds or removes, then authored in the
    /// document.
    fn set_control(
        &mut self,
        index: usize,
        module_id: &str,
        key: &str,
        value: &ControlValue,
    ) -> Applied {
        let own = self.document.has_own_controls() || self.document.has_playing_directions();
        if module_id == PIECE && own {
            return Err(invalid_value(format!(
                "'{module_id}.{key}' is a control of the piece's own, which an edit batch cannot \
                 set yet: write it live, alone or in a group with other controls"
            )));
        }
        self.named_modules.insert(module_id.to_string());
        self.read_authored_controls(module_id);
        let facts = self.module_facts(module_id)?;
        // A part of another control (a cell of a bank) is written, and
        // authored, as the whole it makes.
        let whole = (self.facts.whole_write(module_id, key, value))
            .transpose()
            .map_err(|reason| invalid_value(setter_refused(module_id, key, &reason)))?;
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
        let applied = self.coerced(module_id, key, value, kind)?;
        let asset = self.make_write(module_id, key, &applied)?;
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

    /// Reads the controls running module `id` lists as authored, before the
    /// batch's first write to it, which its writes are checked against.
    fn read_authored_controls(&mut self, id: &str) {
        let read = self.added.contains_key(id) || self.controls_now.contains_key(id);
        if read || !self.has_module(id) {
            return;
        }
        if let Some(controls) = self.facts.authored_controls(id) {
            self.controls_now.insert(id.to_string(), controls);
        }
    }

    /// `value` as control `key` of `module_id`, of `kind`, holds it, by the
    /// coercion a standalone authored write applies, or why a document
    /// cannot author it.
    fn coerced(
        &self,
        module_id: &str,
        key: &str,
        value: &ControlValue,
        kind: &ControlKind,
    ) -> Result<ControlValue, Refusal> {
        // Number text an f32 misreads stays text for a whole-number
        // control, whose module reads it exactly as the write is made.
        let exact = exact_number::keeps_text(value) && self.facts.is_whole(module_id, key);
        let applied = match exact {
            true => value.clone(),
            false => value.clone().coerced_to(kind),
        };
        if !exact && !fits_kind(&applied, kind) {
            return Err(invalid_value(wrong_kind(module_id, key, kind, value)));
        }
        // Only a number control can hold a number once the value fits its
        // kind. A NaN or infinity (a wire number too large for an f32, or
        // text such as "inf") is refused as `check_edit_batch` refuses it.
        if let Some(message) = non_finite_refusal(module_id, key, &applied) {
            return Err(invalid_value(message));
        }
        let spec = self.spec(module_id);
        match spec.and_then(|spec| crate::modules::agent::unauthorable(spec, key)) {
            Some(message) => Err(invalid_value(message)),
            None => Ok(applied),
        }
    }

    /// Makes a write of `value` to `key` on module `module_id` as the batch
    /// has it, taking the controls it then lists, or refuses it as the
    /// module's setter does. Returns whether the control loads the audio
    /// the value names.
    fn make_write(
        &mut self,
        module_id: &str,
        key: &str,
        value: &ControlValue,
    ) -> Result<bool, Refusal> {
        let asset = self.spec(module_id).map_or_else(
            || audio_assets::is_asset_control(key),
            |spec| self.facts.names_audio(&spec.module_type, key),
        );
        // A relative asset path loads against the invention's directory,
        // as a standalone write's does; the document keeps it as written.
        let source_path = self.document.source_path.as_deref();
        let load = audio_assets::resolve_asset_write(source_path, (key, asset), value)
            .map_err(|refusal| invalid_value(format!("control '{module_id}.{key}': {refusal}")))?;
        let modules: Vec<&str> = (self.document.modules.iter())
            .map(|spec| spec.id.as_str())
            .collect();
        let controls = (self.facts)
            .write_control(module_id, key, &load, &modules)
            .map_err(|reason| invalid_value(setter_refused(module_id, key, &reason)))?;
        if let Some(controls) = controls {
            match self.added.get_mut(module_id) {
                Some(facts) => facts.controls = controls,
                None => {
                    self.controls_now.insert(module_id.to_string(), controls);
                }
            }
        }
        Ok(asset)
    }

    fn name_endpoints(&mut self, from: &str, to: &str) {
        self.named_modules.insert(from.to_string());
        self.named_modules.insert(to.to_string());
    }

    /// Module `id`'s entry in the document at this point in the batch.
    fn spec(&self, id: &str) -> Option<&ModuleSpec> {
        self.document.modules.iter().find(|spec| spec.id == id)
    }

    /// Facts for a module that exists at this point in the batch.
    fn module_facts(&self, id: &str) -> Result<ModuleFacts, Refusal> {
        check_exists(self, id)?;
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

impl<F: EditFacts> EditedGraph for Candidate<'_, F> {
    fn has_module(&self, id: &str) -> bool {
        self.spec(id).is_some()
    }

    fn outputs(&self, id: &str) -> Result<Cow<'_, [String]>, Refusal> {
        Ok(match self.added.get(id) {
            Some(facts) => Cow::Borrowed(&facts.outputs),
            None => Cow::Owned(self.module_facts(id)?.outputs),
        })
    }

    fn inputs(&self, id: &str) -> Result<Cow<'_, [String]>, Refusal> {
        Ok(match self.added.get(id) {
            Some(facts) => Cow::Borrowed(&facts.inputs),
            None => Cow::Owned(self.module_facts(id)?.inputs),
        })
    }

    fn has_connection(&self, from: (&str, &str), to: (&str, &str)) -> bool {
        let mut connections = self.document.connections.iter();
        connections.any(|conn| same_connection(conn, from, to))
    }
}

/// Names each module of `document` as `names` says, or refuses the first it
/// lacks with nothing named.
pub(super) fn name_modules(
    document: &mut Invention,
    names: &BTreeMap<String, Option<String>>,
) -> Applied {
    refuse_unknown(document, names.keys())?;
    for (id, name) in names {
        authored_document::name_module(document, id, name.clone());
    }
    Ok(())
}

/// Places each module of `document` where `positions` says, or refuses the
/// first it lacks with nothing placed.
pub(super) fn move_modules(
    document: &mut Invention,
    positions: &BTreeMap<String, Option<Position>>,
) -> Applied {
    refuse_unknown(document, positions.keys())?;
    for (id, position) in positions {
        authored_document::place_module(document, id, *position);
    }
    Ok(())
}

/// Refuses the first of `ids` that names no module of `document`.
fn refuse_unknown<'a>(document: &Invention, mut ids: impl Iterator<Item = &'a String>) -> Applied {
    let known: HashSet<&str> = (document.modules.iter())
        .map(|spec| spec.id.as_str())
        .collect();
    match ids.find(|id| !known.contains(id.as_str())) {
        Some(id) => Err(unknown_module(id)),
        None => Ok(()),
    }
}

/// Matches the way the retained document spells a connection: a missing
/// port name is the empty port, as `RuntimeState::document` writes it.
fn same_connection(conn: &Connection, from: (&str, &str), to: (&str, &str)) -> bool {
    let port = |port: &Option<String>, name: &str| port.as_deref().unwrap_or("") == name;
    conn.from == from.0
        && conn.to == to.0
        && port(&conn.from_port, from.1)
        && port(&conn.to_port, to.1)
}
