//! An edit batch applied to a document with no module built for it.
//!
//! A batch is checked on throwaway builds of the modules it adds, swaps or
//! writes (see `apply`), so one that adds an instrument is refused while
//! the engine lacks a recording it plays. A host that fetches recordings
//! as a piece comes to need them (a browser page) must first learn which
//! the edited document plays: [`edit_unbuilt`] gives it that document.
//!
//! What only a build can tell is taken on trust. A module the batch adds or
//! swaps in has every port its connections name, in the document and in the
//! batch, and every control the batch writes to it, each of the kind of the
//! value written (of the last, where values of two kinds are written to
//! one control); one that replaces a running module of its own type also
//! has that module's controls. A write to a running module is coerced and
//! held by that module as it runs, and is not checked against its rules.
//! So where the batch builds, the document is the one the checked edit
//! gives, unless a module's new type or config changes its ports or
//! controls: a wire to a port the new module lacks stays, say.

use std::collections::HashSet;

use super::{apply_to_candidate, EditFacts, EditedCandidate, GraphFacts, ModuleFacts};
use crate::invention::audio_assets::AudioControls;
use crate::invention::format::Invention;
use crate::invention::runtime::ControlSurfaceInstance;
use crate::module_config::ConfigKey;
use crate::rpc::{check_edit_batch, RpcError, StructuralEdit};
use crate::{ControlKind, ControlValue};

/// Applies `edits` in order to a copy of `document`, whose modules `graph`
/// runs, building none (see the module docs). Refused as the checked edit
/// refuses a batch wherever that shows without a build: its size, a module
/// or module type that does not exist, a running module's missing port or
/// control, a value of the wrong kind for one.
pub(crate) fn edit_unbuilt(
    document: &Invention,
    edits: &[StructuralEdit],
    graph: GraphFacts,
) -> Result<EditedCandidate, RpcError> {
    check_edit_batch(edits)?;
    let mut facts = UnbuiltFacts {
        audio: AudioControls::of(graph.registry.clone()),
        graph,
        document,
        edits,
        replaced: HashSet::new(),
    };
    apply_to_candidate(document, edits, &mut facts).map_err(RpcError::invalid_edit)
}

struct UnbuiltFacts<'a> {
    graph: GraphFacts,
    /// Which controls load the audio they name, as the registry declares.
    audio: AudioControls,
    document: &'a Invention,
    edits: &'a [StructuralEdit],
    /// The ids the batch has added or swapped a module in as: the module
    /// running as one, if any, is no longer the one written.
    replaced: HashSet<String>,
}

impl UnbuiltFacts<'_> {
    /// The running module `id`, while the batch has not replaced it.
    fn running(&self, id: &str) -> Option<&ControlSurfaceInstance> {
        (self.graph.surfaces.get(id)).filter(|_| !self.replaced.contains(id))
    }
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
        self.graph.registry.config_keys(module_type)
    }

    fn names_audio(&self, module_type: &str, key: &str) -> bool {
        self.audio.names_audio(module_type, key)
    }

    fn module(&self, id: &str) -> Option<ModuleFacts> {
        let ports = self.graph.ports.get(id)?;
        let controls = (self.graph.surfaces.get(id).into_iter())
            .flat_map(|surface| surface.controls())
            .map(|meta| (meta.key, meta.kind))
            .collect();
        Some(ModuleFacts {
            inputs: ports.inputs.clone(),
            outputs: ports.outputs.clone(),
            controls,
        })
    }

    fn has_type(&self, module_type: &str) -> bool {
        self.graph.registry.has_type(module_type)
    }

    /// What the module is taken to have, unbuilt (see the module docs).
    fn describe(
        &mut self,
        id: &str,
        module_type: &str,
        _config: &serde_json::Value,
    ) -> Result<ModuleFacts, String> {
        self.replaced.insert(id.to_string());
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
        let same_type = |spec: &&crate::invention::format::ModuleSpec| {
            spec.id == id && spec.module_type == module_type
        };
        if self.document.modules.iter().any(|spec| same_type(&spec)) {
            let running = self.graph.surfaces.get(id).into_iter();
            let controls = running.flat_map(|surface| surface.controls());
            (facts.controls).extend(controls.map(|meta| (meta.key, meta.kind)));
        }
        Ok(facts)
    }

    fn is_event(&self, id: &str, key: &str) -> bool {
        (self
            .running(id)
            .and_then(|surface| surface.declaration(key)))
        .is_some_and(|declared| declared.decl.event)
    }

    fn is_whole(&self, id: &str, key: &str) -> bool {
        self.running(id)
            .is_some_and(|surface| surface.is_whole(key))
    }

    fn whole_write(
        &mut self,
        id: &str,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(String, ControlValue), String>> {
        self.running(id)?.whole_write(key, value)
    }

    fn held_range(&mut self, id: &str, key: &str) -> Option<(f32, f32)> {
        self.running(id)?.held_range(key)
    }
}
