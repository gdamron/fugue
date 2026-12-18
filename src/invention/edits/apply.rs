//! `ApplyEdits` on a running invention: a batch of structural edits checked,
//! validated, planned, prepared and published as one change, or refused with
//! nothing changed.
//!
//! The steps, each on the calling (control) thread:
//!
//! 1. [`check_edit_batch`]: the batch's size and non-finite numbers.
//! 2. [`apply_to_candidate`]: the edits, in order, on a copy of the retained
//!    authored document, checked against the running modules' ports and
//!    controls and the current registry.
//! 3. A throwaway build of the whole candidate with the registry as loaded,
//!    so development definitions are never read from disk again, in
//!    validation mode, so it activates no output (a recording's file, say).
//! 4. A plan from the retained document to the candidate (see
//!    [`plan::plan_edits`]), refused if it reaches past the batch.
//! 5. Preparation: added and rebuilt modules built from their final
//!    configs and given the batch's writes, the next topology compiled,
//!    every control write checked.
//! 6. Commit: one publication, the candidate retained with it, then the
//!    control writes on survivors and one `ControlChanged` per control.
//!    Added and rebuilt modules took theirs in step 5, when built.
//!
//! When another change publishes during steps 4 to 6 (a script's edit, say),
//! the batch is planned and prepared again from the same candidate, as a
//! reload is.

mod arrange;
pub(crate) use arrange::{borrowed, refuse_development_moves, refuse_mixed, saved_in};
mod commit;
pub(crate) use commit::{report_for, write_built};
mod facts;
pub(crate) use facts::GraphFacts;
mod offline;
pub(crate) use offline::check_offline;
mod plan;
pub(crate) use plan::plan_edits;
#[cfg(test)]
mod tests;
mod timed;
mod unbuilt;
pub(crate) use unbuilt::edit_unbuilt;

use std::collections::{HashMap, HashSet};

use super::refusals::{unknown_module, Refusal};
use super::{apply_to_candidate, CandidateWrite, EditedCandidate};
use crate::invention::authored_document;
use crate::invention::builder::InventionBuilder;
use crate::invention::format::Invention;
use crate::invention::reload::RELOAD_ATTEMPTS;
use crate::invention::runtime::{GraphCommandError, RunningInvention};
use crate::rpc::{
    check_edit_batch, truncate_on_char_boundary, ApplyEditsReport, EditFailure, EditFailureReason,
    EditOp, RpcError, RpcErrorCode, StructuralEdit, MODULE_ERROR_BYTES,
};
use crate::traits::ControlSurfaceMap;
use facts::LiveFacts;

/// A batch that passed its checks and validation, ready to plan.
pub(super) struct Batch {
    edit_count: usize,
    candidate: EditedCandidate,
    /// Each candidate module's config with its assets resolved, as the
    /// validation build read it: what added and rebuilt modules are built
    /// from.
    resolved: HashMap<String, serde_json::Value>,
    /// A throwaway copy of each running module the batch writes whose rules
    /// a written value can change, with its writes made in order: what the
    /// prepared check sees for those survivors. Every other survivor is
    /// checked on the module as it runs.
    provisional: ControlSurfaceMap,
    /// The retained document's authored epoch as it was read.
    authored_at: u64,
}

/// Why one attempt at a batch did not commit.
pub(super) enum Refused {
    /// Another change published while the attempt was planned or prepared.
    Moved,
    /// The batch is refused; nothing changed.
    Batch(RpcError),
}

impl From<RpcError> for Refused {
    fn from(error: RpcError) -> Self {
        Self::Batch(error)
    }
}

impl From<GraphCommandError> for Refused {
    fn from(error: GraphCommandError) -> Self {
        match error {
            GraphCommandError::TopologyMoved => Self::Moved,
            other => Self::Batch(graph_refusal(other)),
        }
    }
}

/// The refusal for a batch whose change could not be prepared or published.
///
/// - [`GraphCommandError::AudioThreadStopped`] is `audio_thread_stopped`.
/// - [`GraphCommandError::TopologyMoved`] (still moving after every attempt)
///   and [`GraphCommandError::QueueFull`] are `internal`.
/// - Anything else (a module that does not build, a connection or schedule
///   that does not resolve) is `module_build_failed`, with no edit detail:
///   every edit applied, so no single one is to blame.
pub(crate) fn graph_refusal(error: GraphCommandError) -> RpcError {
    match error {
        GraphCommandError::AudioThreadStopped
        | GraphCommandError::TopologyMoved
        | GraphCommandError::QueueFull => RpcError::from(error),
        other => build_failed("could not be prepared", other.to_string()),
    }
}

/// A `module_build_failed` refusal, with the module's reason cut to about
/// [`MODULE_ERROR_BYTES`].
pub(crate) fn build_failed(what: &str, mut reason: String) -> RpcError {
    truncate_on_char_boundary(&mut reason, MODULE_ERROR_BYTES);
    RpcError::new(
        RpcErrorCode::ModuleBuildFailed,
        format!("the edited invention {what}: {reason}; nothing was applied"),
    )
}

/// Checks each control's final value against `surfaces`, the directory as
/// the batch leaves it, refusing the first the module would refuse at its
/// edit's index. Every write was already checked in order on the module as
/// the batch had it (see [`EditFacts::write_control`]); this pass adds what only
/// the whole directory can tell, such as whether a schedule's targets
/// resolve. A control the module no longer lists at the end (a degree a
/// later edit's count hid) is skipped: it was checked where it was written.
///
/// [`EditFacts::write_control`]: super::EditFacts::write_control
fn check_writes(surfaces: &ControlSurfaceMap, candidate: &EditedCandidate) -> Result<(), RpcError> {
    for candidate in candidate.final_writes() {
        let write = &candidate.write;
        let refuse = |reason: String| refused_write(candidate, reason);
        let surface = surfaces
            .get(&write.module_id)
            .ok_or_else(|| refuse("the module has no controls".to_string()))?;
        // A control the module no longer has at the end (a degree a later
        // count hid, or a development's alias for one) was checked where it
        // was written.
        let listed = surface.controls().iter().any(|meta| meta.key == write.key);
        if !listed || surface.get_control(&write.key).is_err() {
            continue;
        }
        surface
            .validate_control(&write.key, &write.value, surfaces)
            .map_err(refuse)?;
    }
    Ok(())
}

/// The candidate as validation builds it: a sample entry a surviving
/// module's `asset.N` write changed keeps the entry `document` has.
///
/// The write is recorded in the entry it names, where a build would load
/// it. A survivor is not built from the candidate: the write is made on the
/// running module at commit, and a sample that does not load there is
/// reported in `controls_failed` with the batch committed, so it must not
/// fail the validation build first.
fn validation_probe(document: &Invention, candidate: &EditedCandidate) -> Invention {
    let mut probe = candidate.document.clone();
    for write in candidate.control_writes.iter().map(|write| &write.write) {
        let Some(index) = write
            .key
            .strip_prefix("asset.")
            .and_then(|index| index.parse::<usize>().ok())
        else {
            continue;
        };
        let retained = document
            .modules
            .iter()
            .find(|spec| spec.id == write.module_id);
        let probed = probe
            .modules
            .iter_mut()
            .find(|spec| spec.id == write.module_id);
        let (Some(retained), Some(probed)) = (retained, probed) else {
            continue;
        };
        if candidate.replaced.contains(&write.module_id)
            || retained.module_type != probed.module_type
        {
            continue;
        }
        for list in ["samples", "zones"] {
            let before = retained
                .config
                .get(list)
                .and_then(|entries| entries.get(index));
            let after = probed
                .config
                .get_mut(list)
                .and_then(|entries| entries.get_mut(index));
            if let (Some(before), Some(after)) = (before, after) {
                *after = before.clone();
            }
        }
    }
    probe
}

/// Whether `edits` change no module: only control writes, moves and names.
/// Each write names a module that survives the batch, since none adds one.
fn builds_no_module(edits: &[StructuralEdit]) -> bool {
    (edits.iter()).all(|edit| {
        matches!(
            edit,
            StructuralEdit::SetControl { .. }
                | StructuralEdit::MoveModules { .. }
                | StructuralEdit::NameModules { .. }
        )
    })
}

/// Whether every edit in a non-empty batch is a `move_modules` or a
/// `name_modules`, which change the document's presentation alone.
pub(crate) fn only_presentation(edits: &[StructuralEdit]) -> bool {
    !edits.is_empty()
        && (edits.iter()).all(|edit| {
            matches!(
                edit,
                StructuralEdit::MoveModules { .. } | StructuralEdit::NameModules { .. }
            )
        })
}

/// The `invalid_edit` refusal for a control write the module refused, at
/// its edit's index.
fn refused_write(candidate: &CandidateWrite, mut reason: String) -> RpcError {
    let write = &candidate.write;
    truncate_on_char_boundary(&mut reason, MODULE_ERROR_BYTES);
    RpcError::invalid_edit(EditFailure::new(
        candidate.edit_index,
        EditOp::SetControl,
        EditFailureReason::InvalidControlValue,
        format!(
            "module '{}' refused the value for control '{}': {reason}",
            write.module_id, write.key
        ),
    ))
}

impl RunningInvention {
    /// Applies a batch of structural edits as one change: every edit lands
    /// in one publication and one retained document, or none does.
    ///
    /// The batch is applied to a copy of the retained authored document and
    /// validated as a whole before anything is published. Modules the batch
    /// does not touch keep their instance and phase. Control values written
    /// to surviving modules are applied right after the publication is
    /// queued: a declared control's write is a request behind it, so it never
    /// leads the new topology; an undeclared control's may lead by up to one
    /// block.
    /// Added and rebuilt modules are built from their final configs, and the
    /// batch's writes to them are made through their setters as soon as they
    /// are built, before they are prepared: a control's key need not be the
    /// config key its module is built from. After the commit,
    /// one `ControlChanged` per control the batch wrote is announced to the
    /// event sink. The caller announces the new topology after that.
    ///
    /// A batch of `move_modules` and `name_modules` edits alone changes the
    /// retained document's layout and names and nothing else (see
    /// `Self::present_modules`).
    ///
    /// Refusals change nothing (no module, connection, control, document or
    /// event):
    ///
    /// - `invalid_request`: the batch is empty or too large.
    /// - `invalid_edit`, with the edit's index: an edit cannot apply, or a
    ///   control value is one the module refuses.
    /// - `module_build_failed`, with no edit detail: the edited invention
    ///   does not build, or its change cannot be prepared.
    /// - `unsupported`: the invention keeps no authored document to edit.
    /// - `audio_thread_stopped`: the audio thread is gone.
    /// - `internal`: the invention changed underneath the batch in a way the
    ///   batch would undo, or kept changing through every attempt.
    ///
    /// A control write that passed every check but still fails when made
    /// does not refuse the batch: it is listed in
    /// [`ApplyEditsReport::controls_failed`], and the retained document keeps
    /// what it authored for the control before the batch, never a value a
    /// performed write set.
    ///
    /// The batch is planned from the retained authored document, not from
    /// the configs the runtime built its modules from (see
    /// `docs/apply-edits.md`). When another edit changes the graph while the
    /// batch is planned or prepared, it is planned and prepared again from
    /// the same candidate, up to three times in all.
    pub fn apply_edits(&mut self, edits: &[StructuralEdit]) -> Result<ApplyEditsReport, RpcError> {
        if only_presentation(edits) {
            return self.present_modules(edits);
        }
        arrange::refuse_mixed(edits, false)?;
        let mut batch = self.live.graph_policy().run(|| self.batch(edits, false))?;
        let mut attempt = 1;
        loop {
            self.rebatch(edits, &mut batch, false)?;
            // Read before planning, as reload does: a change landing after
            // this read is caught when the prepared change publishes.
            let base = self.live.generation();
            // Built under the running graph's policy, read after `base`.
            let policy = self.live.graph_policy();
            let result = policy
                .run(|| self.prepare_edits(base, &batch, false))
                .and_then(|prepared| self.commit_edits(prepared, &batch));
            match result {
                Ok(report) => return Ok(report),
                Err(Refused::Moved) if attempt < RELOAD_ATTEMPTS => attempt += 1,
                Err(Refused::Moved) => return Err(graph_refusal(GraphCommandError::TopologyMoved)),
                Err(Refused::Batch(error)) => return Err(error),
            }
        }
    }

    /// A batch of `move_modules` and `name_modules` edits alone: written
    /// straight into the retained document's layout and names under the
    /// publisher, all or nothing. It publishes nothing, cancels no timed
    /// edit waiting (whose adoption keeps the layout as moved and the names
    /// as given, see `Invention::carry_presentation`), builds nothing and
    /// announces nothing, so a drag on the canvas or a rename is never
    /// heard. Refused as any batch is: by size, by a bad name or position,
    /// or by a module that does not exist (`unknown_module` at its edit).
    ///
    /// A move inside a development (its `development`) is saved in that
    /// development's own document: the piece's, or the one file it writes
    /// (see the `arrange` module), refused with nothing changed when it
    /// cannot be.
    fn present_modules(&mut self, edits: &[StructuralEdit]) -> Result<ApplyEditsReport, RpcError> {
        check_edit_batch(edits)?;
        for (index, edit) in edits.iter().enumerate() {
            edit.check_names(index).map_err(RpcError::invalid_edit)?;
        }
        // Checked against the definitions of what is playing: a timed reload
        // already landed is adopted first, and one that lands as the lock is
        // taken changes them, so the moves are checked again once.
        self.live.adopt_landed();
        for attempt in 0.. {
            let arranged = self.arrangements(edits)?;
            if let Some(report) = self.present_arranged(edits, arranged)? {
                return Ok(report);
            }
            if attempt > 0 {
                break;
            }
        }
        Err(RpcError::new(
            RpcErrorCode::InvalidRequest,
            "the piece's developments changed while this move inside one was made; read \
             the development again, then move it again; nothing was applied",
        ))
    }

    /// [`Self::present_modules`] with its development moves checked:
    /// `None`, with nothing applied, when the definitions they were checked
    /// against changed before the lock was taken.
    fn present_arranged(
        &self,
        edits: &[StructuralEdit],
        arranged: arrange::Arranged,
    ) -> Result<Option<ApplyEditsReport>, RpcError> {
        self.live.edit_document(|state| {
            if !arranged.checked_against(&state.developments) {
                return Ok(None);
            }
            let untouched = state.modules.len();
            let document = state.document.as_mut().ok_or_else(|| {
                RpcError::new(
                    RpcErrorCode::Unsupported,
                    "the running invention keeps no authored document to edit; \
                     nothing was applied",
                )
            })?;
            let ids: HashSet<&str> = (document.modules.iter())
                .map(|spec| spec.id.as_str())
                .collect();
            let mut edited = document.clone();
            for (index, edit) in edits.iter().enumerate() {
                let unknown = |id: &str| {
                    let Refusal(reason, message) = unknown_module(id);
                    RpcError::invalid_edit(EditFailure::new(index, edit.op(), reason, message))
                };
                match edit {
                    StructuralEdit::MoveModules {
                        development: Some(_),
                        ..
                    } => {}
                    StructuralEdit::MoveModules { positions, .. } => {
                        for (id, position) in positions {
                            if !ids.contains(id.as_str()) {
                                return Err(unknown(id));
                            }
                            authored_document::place_module(&mut edited, id, *position);
                        }
                    }
                    StructuralEdit::NameModules { names } => {
                        for (id, name) in names {
                            if !ids.contains(id.as_str()) {
                                return Err(unknown(id));
                            }
                            authored_document::name_module(&mut edited, id, name.clone());
                        }
                    }
                    _ => unreachable!("only moves and names take this path"),
                }
            }
            arrange::arrange(&mut state.developments, &mut edited, arranged)?;
            let document = state.document.as_mut().expect("checked above");
            *document = edited;
            Ok(Some(ApplyEditsReport {
                edit_count: edits.len(),
                untouched,
                ..ApplyEditsReport::default()
            }))
        })
    }

    /// Applies `edits` again, as [`Self::batch`] does, to the retained
    /// document once it has recorded an authored write since `batch` read
    /// it: the batch's document then holds it.
    fn rebatch(
        &self,
        edits: &[StructuralEdit],
        batch: &mut Batch,
        timed: bool,
    ) -> Result<(), RpcError> {
        if self.live.authored_epoch() != batch.authored_at {
            *batch = self.live.graph_policy().run(|| self.batch(edits, timed))?;
        }
        Ok(())
    }

    /// Checks `edits`, applies them to a copy of the retained document and
    /// validates the result (steps 1 to 3), changing nothing. A `timed`
    /// batch is always validated whole, as it lands later.
    fn batch(&self, edits: &[StructuralEdit], timed: bool) -> Result<Batch, RpcError> {
        check_edit_batch(edits)?;
        // Authored writes still waiting to apply, read before the document
        // so none applies unseen in between (one read in both is made twice).
        let waiting = self.live.pending_requests().into_iter();
        let waiting = waiting.map(|(_, write)| write).collect();
        // A timed edit that has landed is adopted first, so the batch reads
        // the document that is playing; adopted later (when the publisher
        // is next locked) its changes would read as the batch's own.
        self.live.adopt_landed();
        let (authored_at, document) = {
            let state = self.state.lock().unwrap();
            (state.authored_epoch, state.document())
        };
        let document = document.ok_or_else(|| {
            RpcError::new(
                RpcErrorCode::Unsupported,
                "the running invention keeps no authored document to edit; nothing was applied",
            )
        })?;
        let mut facts = LiveFacts::new(self, &document, waiting);
        let candidate =
            apply_to_candidate(&document, edits, &mut facts).map_err(RpcError::invalid_edit)?;
        // Checked first against the directory as the batch will leave it, so
        // a value the module refuses is refused at its edit even where
        // building the edited invention would fail on it (an option written
        // into a config the module type parses). Checked again against the
        // prepared directory before publishing.
        check_writes(&facts.directory_after(&candidate.document), &candidate)?;
        let provisional = facts.into_provisional();
        // A batch applied at once that only writes controls (and moves or
        // names modules) leaves every module as it runs: its candidate is
        // the document with values authored, each write already checked, so
        // it builds none. A write naming audio is validated whole still: only
        // a build loads the file it names.
        let writes_only = !timed
            && builds_no_module(edits)
            && !(candidate.control_writes.iter()).any(|write| write.asset);
        let resolved = match writes_only {
            true => HashMap::new(),
            false => self.validate_candidate(&validation_probe(&document, &candidate))?,
        };
        Ok(Batch {
            edit_count: edits.len(),
            candidate,
            resolved,
            provisional,
            authored_at,
        })
    }

    /// Builds the whole candidate and throws the build away, returning each
    /// module's config with its assets resolved. Built with the registry as
    /// loaded, which already carries every development's factory, so the
    /// candidate's developments are not registered (or read from disk)
    /// again, nested ones included, and its configs are resolved against
    /// the developments as loaded. Built in validation mode, so no module
    /// activates an output: a sink recording to a file is not built again
    /// over the file it is writing. Changes nothing.
    fn validate_candidate(
        &self,
        candidate: &Invention,
    ) -> Result<HashMap<String, serde_json::Value>, RpcError> {
        let mut probe = candidate.clone();
        probe.developments.clear();
        // Its configs resolve against the developments as loaded: an
        // instance's keys name what its development exposes under them.
        let loaded = self.definitions().loaded().clone();
        let builder =
            InventionBuilder::with_registry(self.sample_rate, self.registry().for_validation())
                .with_loaded(loaded);
        let (built, _) = builder
            .build(probe)
            .map_err(|error| build_failed("does not build", error.to_string()))?;
        let resolved = built
            .state
            .lock()
            .unwrap()
            .modules
            .iter()
            .map(|(id, info)| (id.clone(), info.config.clone()))
            .collect();
        Ok(resolved)
    }
}
