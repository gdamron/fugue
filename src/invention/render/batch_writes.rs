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

use super::RenderEngine;
use crate::invention::edits::{check_offline, EditedCandidate, GraphFacts};
use crate::invention::format::{Invention, ModuleSpec};
use crate::invention::publish::Contested;
use crate::invention::reload::LoadedDevelopments;
use crate::invention::runtime::GraphCommandError;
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
    pub module_id: String,
    pub config: serde_json::Value,
}

/// A batch checked as the daemon checks it, with its control writes.
pub(super) struct CheckedBatch {
    pub(super) candidate: EditedCandidate,
    /// For a batch of `set_control` edits alone, unplanned: the view of the
    /// retained document its check read (see [`writes_view`]), as it was
    /// before the batch. The candidate is that view edited, not the whole
    /// document, so the commit makes the writes in the retained document
    /// itself, and a write that fails as it is made takes back what this
    /// view held for its control.
    pub(super) writes_view: Option<Invention>,
}

impl CheckedBatch {
    /// The candidate, holding the whole edited document: never one checked
    /// on a view, which only a batch of `set_control` edits alone, unplanned,
    /// is, and which is neither planned nor retained.
    pub(super) fn whole(&self) -> &EditedCandidate {
        debug_assert!(self.writes_view.is_none(), "a writes view is not whole");
        &self.candidate
    }

    /// [`Self::whole`], taken.
    pub(super) fn into_whole(self) -> EditedCandidate {
        debug_assert!(self.writes_view.is_none(), "a writes view is not whole");
        self.candidate
    }
}

impl RenderEngine {
    /// The batch checked as the daemon checks it, with its control writes,
    /// when it has a `set_control` or `always`; `None`, checking nothing
    /// more, otherwise. Changes nothing.
    ///
    /// A batch of `set_control` edits alone, unless `always`, is checked on
    /// a view of the retained document holding what its writes read (see
    /// [`writes_view`]) rather than on a copy of all of it: a long inlined
    /// score is neither copied nor freed, and every check and refusal is
    /// the same, made by the same code on the same facts.
    pub(super) fn checked_batch(
        &self,
        edits: &[StructuralEdit],
        always: bool,
    ) -> Result<Option<CheckedBatch>, RpcError> {
        if !always && !(edits.iter()).any(|edit| matches!(edit, StructuralEdit::SetControl { .. }))
        {
            return Ok(None);
        }
        let writes_only =
            !always && (edits.iter()).all(|edit| matches!(edit, StructuralEdit::SetControl { .. }));
        // The document and the developments read together, under one lock.
        let (document, developments) = {
            let state = self.state.lock().unwrap();
            let document = match writes_only {
                true => (state.document.as_ref()).map(|document| writes_view(document, edits)),
                false => state.document(),
            };
            (document, state.developments.loaded().clone())
        };
        let document = document.ok_or_else(|| {
            RpcError::new(
                RpcErrorCode::Unsupported,
                "the render keeps no authored document to edit; nothing was applied",
            )
        })?;
        let candidate = check_offline(&document, edits, self.facts_with(developments))?;
        Ok(Some(CheckedBatch {
            candidate,
            writes_view: writes_only.then_some(document),
        }))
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

    /// Makes the checked batch's writes once its graph change committed, as
    /// the daemon's commit does: the candidate becomes the retained
    /// document, and each module that survived the change is written, in
    /// batch order, unrecorded unless `contested` says a timed authored
    /// write contests it. Modules the batch added, swapped or rebuilt were built
    /// with their writes, but for those `carried`, which took over the
    /// running instance and are written as survivors are. A write that
    /// fails as it is made is reported, and the document takes back what it
    /// held for the control.
    ///
    /// A batch checked on a view of the document (see
    /// [`CheckedBatch::writes_view`]) is recorded in the retained document
    /// itself, under the same lock, as the candidate recorded it: each
    /// write that is not an event, in batch order. Reading under that lock
    /// sees the document before the batch or after it, never part way.
    pub(super) fn commit_writes(
        &self,
        edits: &[StructuralEdit],
        (checked, carried): (CheckedBatch, &[String]),
        contested: &Contested,
    ) -> RenderEditsReport {
        let CheckedBatch {
            candidate,
            writes_view,
        } = checked;
        let built: HashSet<&str> = (edits.iter())
            .filter_map(|edit| super::batch::builds_module(edit).map(|(id, ..)| id))
            .filter(|id| !carried.iter().any(|carried| carried == id))
            .collect();
        let previous = {
            let mut state = self.state.lock().unwrap();
            for write in candidate.control_writes.iter().map(|c| &c.write) {
                if !built.contains(write.module_id.as_str()) {
                    state.write_stored_control(&write.module_id, &write.key, &write.value);
                }
            }
            let previous = match writes_view {
                Some(view) => {
                    if let Some(document) = state.document.as_mut() {
                        self.record_writes(document, &candidate);
                    }
                    Some(view)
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
                // Its stored config too, so a later reload compares with
                // what it plays (a survivor's was written above).
                if built.contains(write.module_id.as_str()) {
                    state.write_stored_control(&write.module_id, &write.key, &write.value);
                }
            }
            previous
        };
        let snapshot = self.snapshot();
        let source_path = candidate.document.source_path.as_deref();
        // Each control is settled by its last write: an earlier failure a
        // later write made good is not a failure.
        let mut last: HashMap<(&str, &str), Option<String>> = HashMap::new();
        for written in &candidate.control_writes {
            let write = &written.write;
            if built.contains(write.module_id.as_str()) {
                continue;
            }
            let asset = (write.key.as_str(), written.asset);
            let load = audio_assets::resolve_checked_asset_write(source_path, asset, &write.value);
            let control = (write.module_id.as_str(), write.key.as_str());
            let made = snapshot.set_control_committed(control, load, contested);
            let outcome = made.err().map(|error| match error {
                GraphCommandError::ControlError(message) => message,
                other => other.to_string(),
            });
            last.insert((write.module_id.as_str(), write.key.as_str()), outcome);
        }
        let mut report = RenderEditsReport::default();
        let mut modules: Vec<&str> = Vec::new();
        for written in candidate.final_writes() {
            let write = &written.write;
            let control = (write.module_id.as_str(), write.key.as_str());
            if !modules.contains(&control.0) {
                modules.push(control.0);
            }
            let Some(Some(mut error)) = last.get(&control).cloned() else {
                let named = WrittenControl::new(&write.module_id, &write.key);
                report
                    .batch
                    .controls_written
                    .push(named.clamped(written.clamped));
                continue;
            };
            if let Ok(actual) = snapshot.get_control(control.0, control.1) {
                let mut state = self.state.lock().unwrap();
                state.restore_authored_control(previous.as_ref(), control, &actual);
            }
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
        for module_id in modules {
            let spec = document.and_then(|d| d.modules.iter().find(|spec| spec.id == module_id));
            if let Some(spec) = spec {
                report.configs.push(AuthoredConfig {
                    module_id: module_id.to_string(),
                    config: spec.config.clone(),
                });
            }
        }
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
