//! An edit batch applied to a document whose new modules may not build yet.
//!
//! A batch is checked on throwaway builds of the modules it adds, swaps or
//! writes (see `facts`), so one that adds an instrument is refused while
//! the engine lacks a recording it plays. A host that fetches recordings
//! as a piece comes to need them (a browser page) must first learn which
//! the edited document plays: [`edit_unbuilt`] gives it that document.
//!
//! It is the checked edit (see `offline`), on the same facts, except that a
//! module the batch adds or swaps in whose build is refused is taken on
//! trust. Such a module has every port its connections name, in the
//! document and in the batch, and every control the batch writes to it,
//! each of the kind of the value written (of the last, where values of two
//! kinds are written to one control). A write to it is kept as sent: not
//! checked, not clamped, not respelled as the option it names, and not
//! mapped from a part to the whole it makes. So a wire to a port the module
//! will lack stays. And a module on trust is in no directory, so while
//! there is one, a write another module refuses is kept as sent too (a
//! schedule is refused for targeting it), and nothing is checked against
//! the directory the batch leaves. The checked edit judges all of it.

use std::collections::{BTreeMap, HashSet};

use super::facts::{GraphFacts, LiveFacts};
use super::{check_writes, EditedCandidate};
use crate::invention::edits::{apply_to_candidate, EditFacts, ModuleFacts};
use crate::invention::format::Invention;
use crate::invention::shown_controls::ShownControl;
use crate::module_config::ConfigKey;
use crate::rpc::{check_edit_batch, RpcError, StructuralEdit};
use crate::{ControlKind, ControlValue};

/// Applies `edits` in order to a copy of `document`, whose modules `graph`
/// runs, as [`check_offline`](super::check_offline) does, taking on trust
/// each module the batch adds or swaps in that does not build (see the
/// module docs). With none on trust it is that check, refusals included.
pub(crate) fn edit_unbuilt(
    document: &Invention,
    edits: &[StructuralEdit],
    graph: GraphFacts,
) -> Result<EditedCandidate, RpcError> {
    check_edit_batch(edits)?;
    let mut facts = UnbuiltFacts {
        live: LiveFacts::of(graph, document, Vec::new()),
        document,
        edits,
        trusted: HashSet::new(),
    };
    let candidate =
        apply_to_candidate(document, edits, &mut facts).map_err(RpcError::invalid_edit)?;
    if facts.trusted.is_empty() {
        check_writes(&facts.live.directory_after(&candidate.document), &candidate)?;
    }
    Ok(candidate)
}

struct UnbuiltFacts<'d> {
    /// The checked edit's facts, which answer for every module that builds.
    live: LiveFacts<'d>,
    document: &'d Invention,
    edits: &'d [StructuralEdit],
    /// The modules on trust, by id: each one the batch added or swapped in
    /// whose build was refused, until the batch removes or replaces it.
    trusted: HashSet<String>,
}

/// The kind a control is taken to be from a value written to it.
fn kind_of(value: &ControlValue) -> ControlKind {
    match value {
        ControlValue::Number(_) => ControlKind::Number {
            min: f32::MIN,
            max: f32::MAX,
            hints: Default::default(),
        },
        ControlValue::Bool(_) => ControlKind::Bool,
        ControlValue::String(_) => ControlKind::String { options: None },
    }
}

impl EditFacts for UnbuiltFacts<'_> {
    fn config_keys(&self, module_type: &str) -> &'static [ConfigKey] {
        self.live.config_keys(module_type)
    }

    fn names_audio(&self, module_type: &str, key: &str) -> bool {
        self.live.names_audio(module_type, key)
    }

    fn module(&self, id: &str) -> Option<ModuleFacts> {
        self.live.module(id)
    }

    fn has_type(&self, module_type: &str) -> bool {
        self.live.has_type(module_type)
    }

    /// The module as built, or what it is taken to have on trust when its
    /// build is refused (see the module docs).
    fn describe(
        &mut self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
        ranges: &[ShownControl],
    ) -> Result<ModuleFacts, String> {
        if let Ok(facts) = self.live.describe(id, module_type, config, ranges) {
            self.trusted.remove(id);
            return Ok(facts);
        }
        self.trusted.insert(id.to_string());
        let mut facts = ModuleFacts::default();
        let wired = (self.document.connections.iter()).map(|wire| {
            let port = |port: &Option<String>| port.clone().unwrap_or_default();
            (
                &wire.from,
                port(&wire.from_port),
                &wire.to,
                port(&wire.to_port),
            )
        });
        let connected = self.edits.iter().filter_map(|edit| match edit {
            StructuralEdit::Connect {
                from,
                from_port,
                to,
                to_port,
            } => Some((from, from_port.clone(), to, to_port.clone())),
            _ => None,
        });
        for (from, from_port, to, to_port) in wired.chain(connected) {
            if from == id {
                facts.outputs.push(from_port);
            }
            if to == id {
                facts.inputs.push(to_port);
            }
        }
        for edit in self.edits {
            if let StructuralEdit::SetControl {
                module_id,
                key,
                value,
            } = edit
            {
                if module_id == id {
                    facts.controls.insert(key.clone(), kind_of(value));
                }
            }
        }
        Ok(facts)
    }

    fn forget(&mut self, id: &str) {
        self.trusted.remove(id);
        self.live.forget(id);
    }

    fn authored_controls(&mut self, id: &str) -> Option<BTreeMap<String, ControlKind>> {
        self.live.authored_controls(id)
    }

    fn write_control(
        &mut self,
        id: &str,
        key: &str,
        value: &ControlValue,
        modules: &[&str],
    ) -> Result<Option<BTreeMap<String, ControlKind>>, String> {
        if self.trusted.contains(id) {
            return Ok(None);
        }
        match self.live.write_control(id, key, value, modules) {
            // Refused perhaps only for naming a module on trust.
            Err(_) if !self.trusted.is_empty() => Ok(None),
            answer => answer,
        }
    }

    fn is_event(&self, id: &str, key: &str) -> bool {
        !self.trusted.contains(id) && self.live.is_event(id, key)
    }

    fn is_whole(&self, id: &str, key: &str) -> bool {
        !self.trusted.contains(id) && self.live.is_whole(id, key)
    }

    fn whole_write(
        &mut self,
        id: &str,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(String, ControlValue), String>> {
        if self.trusted.contains(id) {
            return None;
        }
        self.live.whole_write(id, key, value)
    }

    fn held_range(&mut self, id: &str, key: &str) -> Option<(f32, f32)> {
        if self.trusted.contains(id) {
            return None;
        }
        self.live.held_range(id, key)
    }
}
