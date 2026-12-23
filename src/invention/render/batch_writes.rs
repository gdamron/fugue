//! The `set_control` edits of a batch on an offline render: checked as the
//! daemon checks them, on a copy of the render's retained document, and
//! made once the batch's graph change commits.
//!
//! The render keeps the document it loaded, updated by each edit, as the
//! daemon keeps its retained document, but the browser engine (`wasm`) has
//! no call to export it. So the report gives each written module's config
//! as that document now holds it, which a host keeping its own copy of the
//! document puts in place of the module's config there.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::batch::built_ids;
use super::control_writes::failure_reason;
use super::RenderEngine;
use crate::invention::edits::{check_offline, EditedCandidate, GraphFacts};
use crate::invention::format::{Invention, ModuleSpec};
use crate::invention::publish::Contested;
use crate::invention::reload::LoadedDevelopments;
use crate::invention::{audio_assets, authored_document};
use crate::rpc::{
    truncate_on_char_boundary, ApplyEditsReport, ControlWriteFailure, RpcError, RpcErrorCode,
    StructuralEdit, WrittenControl, MODULE_ERROR_BYTES,
};

/// What a committed batch on an offline render did: the daemon's
/// [`ApplyEditsReport`], by the same names and meanings, and the configs a
/// host needs to keep its own copy of the document.
///
/// [`RenderEngine::apply_edits`] fills the report's control fields and
/// `swapped` and leaves its structural part (`added`, `removed`, `rebuilt`
/// and the counts) empty, planning nothing beyond the change itself;
/// [`RenderEngine::apply_edits_planned`] plans and fills all of it, as the
/// daemon does.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RenderEditsReport {
    /// What the daemon's report says of the same batch.
    #[serde(flatten)]
    pub batch: ApplyEditsReport,
    /// The config of each module a `set_control` wrote, once, in
    /// first-written order, as the render's retained document now holds
    /// it: the written values are its starting values. Empty for a batch
    /// without a `set_control`.
    pub configs: Vec<AuthoredConfig>,
}

/// One module's config as the render's retained document holds it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AuthoredConfig {
    /// The module's id.
    pub module_id: String,
    /// Its whole config, as a document's `config` holds it.
    pub config: serde_json::Value,
}

/// A batch checked, by what is left to do once its graph change commits.
pub(super) enum CheckedBatch {
    /// No edit writes a control and nothing asked for its document: the
    /// graph's change is all of it, and checks its edits as it is made.
    Structure,
    /// No edit writes a control: the edited document is to be retained.
    Document(EditedCandidate),
    /// Its `set_control` edits are to be made and recorded.
    Writes(CheckedWrites),
}

/// The control writes of a checked batch.
pub(super) struct CheckedWrites {
    /// The retained document, or the view of it, edited.
    pub(super) candidate: EditedCandidate,
    /// For a batch checked on a view (see [`writes_view`]), that view before
    /// it, which holds what a write that fails as it is made takes back.
    /// Such a candidate is never to be retained or planned from.
    view: Option<Box<Invention>>,
}

impl CheckedBatch {
    /// The edited document, or the view of it, if the batch was checked on
    /// one.
    pub(super) fn candidate(&self) -> Option<&EditedCandidate> {
        match self {
            Self::Structure => None,
            Self::Document(candidate) => Some(candidate),
            Self::Writes(writes) => Some(&writes.candidate),
        }
    }

    /// [`Self::candidate`], when the batch writes a control.
    pub(super) fn writes(&self) -> Option<&EditedCandidate> {
        match self {
            Self::Writes(writes) => Some(&writes.candidate),
            _ => None,
        }
    }
}

impl RenderEngine {
    /// The batch checked as the daemon checks it, with its control writes,
    /// when it has a `set_control` or is `planned`; nothing more is checked
    /// otherwise. Changes nothing.
    ///
    /// A batch of `set_control` edits alone, unless `planned`, is checked on
    /// a view of the retained document holding what its writes read (see
    /// [`writes_view`]) rather than on a copy of all of it: a long inlined
    /// score is neither copied nor freed, and every check and refusal is
    /// the same, made by the same code on the same facts.
    pub(super) fn checked_batch(
        &self,
        edits: &[StructuralEdit],
        planned: bool,
    ) -> Result<CheckedBatch, RpcError> {
        let is_write = |edit: &StructuralEdit| matches!(edit, StructuralEdit::SetControl { .. });
        let writes = edits.iter().any(is_write);
        if !writes && !planned {
            return Ok(CheckedBatch::Structure);
        }
        let on_view = !planned && edits.iter().all(is_write);
        // The document and the developments read together, under one lock.
        let (document, developments) = {
            let state = self.state.lock().unwrap();
            let document = match on_view {
                true => (state.document.as_ref()).map(|document| writes_view(document, edits)),
                false => state.document(),
            };
            (document, state.developments.loaded().clone())
        };
        let document = document.ok_or_else(no_document)?;
        let candidate = check_offline(&document, edits, self.facts_with(developments))?;
        Ok(match writes {
            true => CheckedBatch::Writes(CheckedWrites {
                candidate,
                view: on_view.then(|| Box::new(document)),
            }),
            false => CheckedBatch::Document(candidate),
        })
    }

    /// What a batch is checked against: the render's registry, modules,
    /// controls and developments as they are now.
    pub(super) fn graph_facts(&self) -> GraphFacts {
        let developments = self.state.lock().unwrap().developments.loaded().clone();
        self.facts_with(developments)
    }

    /// [`Self::graph_facts`] with `developments` already read.
    fn facts_with(&self, developments: Arc<LoadedDevelopments>) -> GraphFacts {
        GraphFacts {
            registry: self.registry.clone(),
            sample_rate: self.sample_rate,
            ports: self.module_ports.lock().unwrap().clone(),
            surfaces: self.control_surfaces.lock().unwrap().clone(),
            developments,
        }
    }

    /// Makes a checked batch's `writes` once its graph change committed, as
    /// the daemon's commit does: the candidate becomes the retained
    /// document, and each module that survived the change is written, in
    /// batch order, unrecorded unless `contested` says a timed authored
    /// write contests it. Modules the batch added, swapped or rebuilt were
    /// built with their writes, but for those `carried`, which took over
    /// the running instance and are written as survivors are. A write that
    /// fails as it is made is reported, and the document takes back what it
    /// held for the control.
    pub(super) fn commit_writes(
        &self,
        edits: &[StructuralEdit],
        writes: CheckedWrites,
        carried: &[String],
        contested: &Contested,
    ) -> RenderEditsReport {
        let mut built = built_ids(edits);
        built.retain(|id| !carried.iter().any(|carried| carried == id));
        let (candidate, previous) = self.record_batch(writes, &built);
        let failures = self.make_writes(&candidate, &built, contested);
        self.report_writes(&candidate, &failures, &previous)
    }

    /// Records the batch's writes in the modules' stored configs and the
    /// retained document, which the candidate becomes. Returns the candidate
    /// and what the document held before.
    ///
    /// A batch checked on a view of the document is recorded in the retained
    /// document itself, as the candidate recorded it in the view. All of it
    /// is under one lock, so a reader sees the document before the batch or
    /// after it, never part way.
    fn record_batch(
        &self,
        CheckedWrites { candidate, view }: CheckedWrites,
        built: &HashSet<&str>,
    ) -> (EditedCandidate, Option<Invention>) {
        let mut state = self.state.lock().unwrap();
        for write in candidate.control_writes.iter().map(|c| &c.write) {
            if !built.contains(write.module_id.as_str()) {
                state.write_stored_control(&write.module_id, &write.key, &write.value);
            }
        }
        let previous = match view {
            Some(before) => {
                if let Some(document) = state.document.as_mut() {
                    self.record_writes(document, &candidate);
                }
                Some(*before)
            }
            None => state.document.replace(candidate.document.clone()),
        };
        // A swapped module's document entry is the swap's config, which
        // lacks the batch's writes kept across the swap.
        let kept_across = (candidate.control_writes.iter())
            .filter(|c| candidate.kept_across_swap(c))
            .map(|c| &c.write);
        for write in kept_across {
            state.document_write_control(&write.module_id, &write.key, &write.value);
            // Its stored config too, so a later reload compares with what
            // it plays (a survivor's was written above).
            if built.contains(write.module_id.as_str()) {
                state.write_stored_control(&write.module_id, &write.key, &write.value);
            }
        }
        (candidate, previous)
    }

    /// Makes the candidate's writes to the modules not `built` by the batch,
    /// in batch order. Returns why each control's last write failed, if it
    /// did: an earlier failure a later write made good is not one.
    fn make_writes<'a>(
        &self,
        candidate: &'a EditedCandidate,
        built: &HashSet<&str>,
        contested: &Contested,
    ) -> HashMap<(&'a str, &'a str), String> {
        let snapshot = self.snapshot();
        let source_path = candidate.document.source_path.as_deref();
        let mut failures = HashMap::new();
        for written in &candidate.control_writes {
            let control = (written.write.module_id.as_str(), written.write.key.as_str());
            if built.contains(control.0) {
                continue;
            }
            let asset = (control.1, written.asset);
            let value = &written.write.value;
            let load = audio_assets::resolve_checked_asset_write(source_path, asset, value);
            match snapshot.set_control_committed(control, load, contested) {
                Ok(_) => failures.remove(&control),
                Err(error) => failures.insert(control, failure_reason(error)),
            };
        }
        failures
    }

    /// Reports each control the batch wrote, with the configs of the modules
    /// written. A control whose last write is among `failures` takes back in
    /// the document what `previous`, the document before the batch, held.
    fn report_writes(
        &self,
        candidate: &EditedCandidate,
        failures: &HashMap<(&str, &str), String>,
        previous: &Option<Invention>,
    ) -> RenderEditsReport {
        let snapshot = self.snapshot();
        let mut report = RenderEditsReport::default();
        let mut modules: Vec<&str> = Vec::new();
        for written in candidate.final_writes() {
            let write = &written.write;
            let control = (write.module_id.as_str(), write.key.as_str());
            if !modules.contains(&control.0) {
                modules.push(control.0);
            }
            let Some(error) = failures.get(&control) else {
                let named = WrittenControl::new(control.0, control.1).clamped(written.clamped);
                report.batch.controls_written.push(named);
                continue;
            };
            if let Ok(actual) = snapshot.get_control(control.0, control.1) {
                let mut state = self.state.lock().unwrap();
                state.restore_authored_control(previous.as_ref(), control, &actual);
            }
            let mut error = error.clone();
            truncate_on_char_boundary(&mut error, MODULE_ERROR_BYTES);
            report.batch.controls_failed.push(ControlWriteFailure {
                edit_index: written.edit_index,
                module_id: write.module_id.clone(),
                key: write.key.clone(),
                error,
            });
        }
        let state = self.state.lock().unwrap();
        let document = state.document.as_ref();
        let written = modules.iter().filter_map(|id| {
            let modules = &document?.modules;
            modules.iter().find(|spec| spec.id == *id)
        });
        report.configs = written
            .map(|spec| AuthoredConfig {
                module_id: spec.id.clone(),
                config: spec.config.clone(),
            })
            .collect();
        report
    }

    /// Makes `candidate`'s writes in `document`, the retained document it
    /// was checked against a view of, as the candidate made them in that
    /// view: each write that is not an event, in batch order, with the
    /// same rule for the config keys a write replaces.
    fn record_writes(&self, document: &mut Invention, candidate: &EditedCandidate) {
        let stateful = (candidate.control_writes.iter()).filter(|written| !written.event);
        for write in stateful.map(|written| &written.write) {
            let keys = |module_type: &str| self.registry.config_keys(module_type);
            let (id, key) = (write.module_id.as_str(), write.key.as_str());
            authored_document::write_control(document, id, key, &write.value, keys);
        }
    }
}

/// The refusal of a batch on a render that retains no document.
pub(super) fn no_document() -> RpcError {
    RpcError::new(
        RpcErrorCode::Unsupported,
        "the render keeps no authored document to edit; nothing was applied",
    )
}

/// The view of `document` a batch of `set_control` edits alone, `edits`,
/// is checked on: every module's id, type and name, in order, so the batch
/// finds the modules that exist; the config of each module an edit writes,
/// which its write is checked against and recorded in; and the document's
/// own fields, its assets and source path among them, which a written
/// value is resolved against. No other module's config, no connection and
/// no development is copied: nothing a write is checked or recorded with
/// reads them.
fn writes_view(document: &Invention, edits: &[StructuralEdit]) -> Invention {
    let written: HashSet<&str> = (edits.iter())
        .filter_map(|edit| match edit {
            StructuralEdit::SetControl { module_id, .. } => Some(module_id.as_str()),
            _ => None,
        })
        .collect();
    let modules = (document.modules.iter())
        .map(|spec| ModuleSpec {
            id: spec.id.clone(),
            module_type: spec.module_type.clone(),
            name: spec.name.clone(),
            config: match written.contains(spec.id.as_str()) {
                true => spec.config.clone(),
                false => serde_json::Value::Null,
            },
        })
        .collect();
    Invention {
        modules,
        ..document.without_modules()
    }
}
