//! Preparing a planned batch off the audio thread, then committing it as one
//! publication with its control writes and events.

use std::collections::{HashMap, HashSet};

use super::{check_writes, refused_write, Batch, Refused};
use crate::invention::audio_assets;
use crate::invention::edits::EditedCandidate;
use crate::invention::format::{Invention, ModuleSpec};
use crate::invention::orchestration::RuntimeSnapshot;
use crate::invention::publish::{BuiltModule, Contested, GraphChange, PreparedChange};
use crate::invention::reload::ReloadPlan;
use crate::invention::runtime::{GraphCommandError, RunningInvention};
use crate::rpc::{
    truncate_on_char_boundary, ApplyEditsReport, ControlWrite, ControlWriteFailure, RpcError,
    WrittenControl, MODULE_ERROR_BYTES,
};

/// A batch's change, prepared and checked, ready to publish.
pub(super) struct PreparedEdits {
    pub(super) change: PreparedChange,
    pub(super) plan: ReloadPlan,
}

impl RunningInvention {
    /// Plans the batch against the graph as it is now, builds its added and
    /// rebuilt modules from their final configs, prepares the next topology,
    /// and checks every control write against the directory the change will
    /// leave. Changes nothing in the running invention: the modules are built
    /// for real, but a recorder opens its file only once it plays. A
    /// `timed` batch rebuilds fresh any module it writes.
    ///
    /// `base_generation` is read before planning; a change published since
    /// is [`Refused::Moved`], and so is an authored write recorded since the
    /// batch read its document, which the plan would read as the batch's.
    pub(super) fn prepare_edits(
        &self,
        base_generation: u64,
        batch: &Batch,
        timed: bool,
    ) -> Result<PreparedEdits, Refused> {
        // Only a reload adopts a registry, and it cannot run alongside a
        // batch (both take `&mut self`), so this one stays current.
        let registry = self.registry();
        let mut plan = {
            let state = self.state.lock().unwrap();
            if state.authored_epoch != batch.authored_at {
                return Err(Refused::Moved);
            }
            super::plan::plan_edits(&state, &batch.candidate, &registry)?
        };
        // A timed batch writes a module it rebuilds as it builds it, and
        // the instance taking over would play on without those writes: a
        // module the batch writes is rebuilt fresh, as with no take-over.
        if timed {
            let writes = &batch.candidate.control_writes;
            plan.carried.retain(|id| {
                !writes
                    .iter()
                    .any(|candidate| candidate.write.module_id == *id)
            });
        }
        let build = |spec: &ModuleSpec| -> Result<BuiltModule, Refused> {
            let config = batch.resolved.get(&spec.id).unwrap_or(&spec.config);
            let ranges = (batch.candidate.document).ranges_of(&spec.id, &spec.module_type);
            let built = (spec.id.as_str(), spec.module_type.as_str(), config);
            let mut module =
                GraphChange::build_within(&registry, self.sample_rate, built, &ranges)?;
            write_built(&mut module, &spec.id, &batch.candidate)?;
            Ok(module)
        };
        let swapped = plan
            .swapped
            .iter()
            .map(build)
            .collect::<Result<Vec<_>, _>>()?;
        let added = plan
            .added
            .iter()
            .map(build)
            .collect::<Result<Vec<_>, _>>()?;
        let finals = batch.candidate.final_writes();
        let writes = finals.iter().map(|candidate| {
            let write = &candidate.write;
            (write.module_id.as_str(), write.key.as_str(), &write.value)
        });
        let mut change = self.stage_plan(base_generation, &plan, swapped, added, writes)?;
        change.authored_at = Some(batch.authored_at);
        // Survivors are written only at the commit; their throwaway copies
        // already hold the batch's writes.
        let mut directory = change.surfaces.clone();
        for (id, surface) in &batch.provisional {
            if directory.contains_key(id) && !plan_builds(&plan, id) {
                directory.insert(id.clone(), surface.clone());
            }
        }
        check_writes(&directory, &batch.candidate)?;
        Ok(PreparedEdits { change, plan })
    }

    /// Publishes a prepared batch with the candidate as the retained
    /// document, writes the batch's control values, and announces each
    /// control the batch wrote.
    ///
    /// Fails, with nothing changed, only when another change published
    /// since the batch was prepared, or the audio thread is gone. A write
    /// that still fails when made is reported, and the retained document
    /// keeps what it authored for the control before the batch (see
    /// `RuntimeState::restore_authored_control`).
    pub(super) fn commit_edits(
        &self,
        prepared: PreparedEdits,
        batch: &Batch,
    ) -> Result<ApplyEditsReport, Refused> {
        let PreparedEdits { change, plan } = prepared;
        let document = &batch.candidate.document;
        // Added and rebuilt modules took the batch's writes when they were
        // built (see `write_built`), and their stored configs are the configs
        // they were built from, which hold them. Only survivors are written,
        // right after the publication is queued.
        // One taking over the running instance is written as one kept.
        let built: HashSet<&str> = plan
            .added
            .iter()
            .chain(&plan.swapped)
            .map(|spec| spec.id.as_str())
            .filter(|id| !plan.carried.iter().any(|carried| carried == id))
            .collect();
        let mut previous = None;
        // Authored writes wait from the commit to its last survivor write,
        // so none lands between what the commit reads of them and its own
        // writes, unordered against both (see `Committed::contested`).
        let authoring = self.live.authoring();
        let committed = self.live.commit_with(change, |state| {
            let mut document = document.clone();
            if let Some(current) = &state.document {
                document.carry_presentation(current, &batch.candidate.presentation);
                document.carry_development_layouts(current, None);
            }
            previous = state.document.replace(document);
            // A survivor's stored config takes the batch's writes to keys it
            // already has with the document, as an authored `set_control`
            // does (see `RuntimeState::write_stored_control`), so a later
            // reload diffs against what the module plays. In batch order, so
            // each control ends at its last write.
            for candidate in &batch.candidate.control_writes {
                let write = &candidate.write;
                // A swapped module's document entry is the swap's config,
                // which lacks the batch's writes kept across the swap.
                // Its stored config too, so a later reload compares with
                // what it plays.
                let kept_across = batch.candidate.kept_across_swap(candidate);
                if kept_across {
                    state.document_write_control(&write.module_id, &write.key, &write.value);
                }
                if !built.contains(write.module_id.as_str()) || kept_across {
                    state.write_stored_control(&write.module_id, &write.key, &write.value);
                }
            }
        })?;

        let snapshot = self.snapshot();
        let mut report = report_for(&plan, batch.edit_count);
        report.swapped = batch.candidate.swaps.clone();
        report.carried = committed.carried.clone();
        report.warnings = committed.warnings.clone();
        let failures = write_survivors(&snapshot, &batch.candidate, &built, &committed.contested);
        drop(authoring);
        let written =
            self.report_writes(&batch.candidate, failures, previous.as_ref(), &mut report);
        // The old document drops here, off the publisher's lock.
        drop(previous);

        self.follow_up(committed);
        // Writes that applied before the batch's are announced first.
        snapshot.announce_applied();
        for write in written {
            // As written, not read back: a read can return a command's idle
            // state (a trigger reads empty) or a value another writer
            // performed since.
            let value = write.value.clone();
            snapshot.emit_control_changed(&write.module_id, &write.key, value, None);
        }
        Ok(report)
    }

    /// Lists in `report` each control the batch wrote, once, as written or
    /// as failed, and returns the writes made. The retained document gets
    /// back what `previous`, the one before the batch, authored for each
    /// that failed.
    fn report_writes<'b>(
        &self,
        candidate: &'b EditedCandidate,
        mut failures: HashMap<(&'b str, &'b str), String>,
        previous: Option<&Invention>,
        report: &mut ApplyEditsReport,
    ) -> Vec<&'b ControlWrite> {
        let mut actual = Vec::new();
        let mut made = Vec::new();
        for candidate in candidate.final_writes() {
            let write = &candidate.write;
            let Some(mut error) = failures.remove(&(write.module_id.as_str(), write.key.as_str()))
            else {
                let written = WrittenControl::new(&write.module_id, &write.key);
                (report.controls_written).push(written.clamped(candidate.clamped));
                made.push(write);
                continue;
            };
            if let Ok(value) = self.get_control(&write.module_id, &write.key) {
                actual.push((write, value));
            }
            truncate_on_char_boundary(&mut error, MODULE_ERROR_BYTES);
            report.controls_failed.push(ControlWriteFailure {
                edit_index: candidate.edit_index,
                module_id: write.module_id.clone(),
                key: write.key.clone(),
                error,
            });
        }
        if !actual.is_empty() {
            // Per key, so an edit landing since the commit keeps its own
            // changes to the document.
            let mut state = self.state.lock().unwrap();
            for (write, value) in &actual {
                let control = (write.module_id.as_str(), write.key.as_str());
                state.restore_authored_control(previous, control, value);
            }
        }
        made
    }
}

/// Makes the batch's writes to every module but those in `built`, which
/// took theirs as they were built. Returns why each control's last write
/// failed, where it did.
///
/// Every write is made, in batch order, so each lands on the module as the
/// writes before it left it, as they were checked. A control is settled by
/// its last write: an earlier failure a later write made good is not one.
/// Each is unrecorded, the retained document holding the value, unless a
/// timed write contests it.
fn write_survivors<'b>(
    snapshot: &RuntimeSnapshot,
    candidate: &'b EditedCandidate,
    built: &HashSet<&str>,
    contested: &Contested,
) -> HashMap<(&'b str, &'b str), String> {
    let source_path = candidate.document.source_path.as_deref();
    let mut failures = HashMap::new();
    for candidate in &candidate.control_writes {
        let write = &candidate.write;
        if built.contains(write.module_id.as_str()) {
            continue;
        }
        let control = (write.module_id.as_str(), write.key.as_str());
        let asset = (write.key.as_str(), candidate.asset);
        let value = audio_assets::resolve_checked_asset_write(source_path, asset, &write.value);
        match snapshot.set_control_committed(control, value, contested) {
            Ok(_) => failures.remove(&control),
            Err(GraphCommandError::ControlError(message)) => failures.insert(control, message),
            Err(other) => failures.insert(control, other.to_string()),
        };
    }
    failures
}

/// Makes the batch's final writes to a module it adds or rebuilds on the
/// instance just built, before it is attached and prepared for publication,
/// so the prepared module already holds every value and the audio thread
/// adopts nothing new after the swap. A control's key need not be the config
/// key its module is built from (a filter's `type`, say), so the config
/// alone may not carry the value. A write the module refuses refuses the
/// batch at its edit, with nothing published.
pub(crate) fn write_built(
    module: &mut BuiltModule,
    id: &str,
    candidate: &EditedCandidate,
) -> Result<(), RpcError> {
    // Every write, in batch order, as they were checked. Each control is
    // settled by its last write: a failure a later write made good (a sample
    // replaced by one that loads) does not refuse the batch.
    let mut last: HashMap<&str, Option<String>> = HashMap::new();
    let source_path = candidate.document.source_path.as_deref();
    for candidate in &candidate.control_writes {
        let write = &candidate.write;
        if write.module_id != id {
            continue;
        }
        let surface = module
            .surface
            .as_ref()
            .ok_or_else(|| refused_write(candidate, "the module has no controls".to_string()))?;
        let asset = (write.key.as_str(), candidate.asset);
        let load = audio_assets::resolve_checked_asset_write(source_path, asset, &write.value);
        let outcome = surface.set_control(&write.key, load.clone()).err();
        last.insert(write.key.as_str(), outcome);
        // Made again on a replay, failures included, so it ends the same.
        module.writes.push((write.key.clone(), load));
    }
    for candidate in candidate.final_writes() {
        if candidate.write.module_id != id {
            continue;
        }
        if let Some(Some(reason)) = last.get(candidate.write.key.as_str()) {
            return Err(refused_write(candidate, reason.clone()));
        }
    }
    Ok(())
}

/// Whether `plan` builds `id` afresh (added or rebuilt).
pub(super) fn plan_builds(plan: &ReloadPlan, id: &str) -> bool {
    plan.added
        .iter()
        .chain(&plan.swapped)
        .any(|spec| spec.id == id)
}

/// The report's structural part, from the plan.
pub(crate) fn report_for(plan: &ReloadPlan, edit_count: usize) -> ApplyEditsReport {
    let ids = |specs: &[ModuleSpec]| specs.iter().map(|spec| spec.id.clone()).collect();
    ApplyEditsReport {
        edit_count,
        added: ids(&plan.added),
        removed: plan.removed.clone(),
        rebuilt: ids(&plan.swapped),
        carried: plan.carried.clone(),
        controls_written: Vec::new(),
        controls_failed: Vec::new(),
        swapped: Vec::new(),
        connections_added: plan.added_connections.len(),
        connections_removed: plan.removed_connections.len(),
        untouched: plan.unchanged.len(),
        warnings: Vec::new(),
    }
}
