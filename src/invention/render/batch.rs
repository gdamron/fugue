//! A batch of edits on an offline render, applied as one change or refused
//! with nothing changed.
//!
//! The batch takes the wire form of `ApplyEdits` ([`StructuralEdit`]): its
//! five graph operations, `add_module`, `remove_module`, `swap_module`,
//! `connect` and `disconnect`, and `set_control`. Edits apply in order, so
//! a module added at index 0 can be wired at index 1 and tuned at index 2.
//! Modules are built first, outside the graph's lock; then every graph edit
//! goes into one [`GraphChange`], which commits whole or not at all (see
//! [`edit_offline`](crate::invention::publish::edit_offline)). A swap keeps
//! the connections the daemon's keeps, by the same rule
//! ([`kept_by_swap`](crate::invention::publish::kept_by_swap)), and the
//! report lists the ones it removed as the daemon's does.
//!
//! The checks and their refusals are the daemon's (see
//! [`refusals`](crate::invention::edits::refusals)), made in the same
//! order, so the same bad edit is refused with the same reason and message.
//! A refusal of the batch as a whole, a schedule it leaves unable to
//! resolve, has the daemon's code and names the same scheduler and reason;
//! one whose schedule targets a module the batch removes also says to
//! write the schedule in the same change.
//!
//! A batch with a `set_control` is first checked as the daemon checks one,
//! on a copy of the render's retained document (see `batch_writes`). The
//! presentation operations (`move_modules`, `name_modules`) are checked in
//! their turn and change no module; here, and for an `add_module`'s
//! `name`, the document's presentation is left as it was unless the batch
//! is planned (see `planned`). A move inside a development is refused: the
//! render keeps no development's own document.

use super::{RenderEditsReport, RenderEngine};
use crate::invention::edits::refusals::{
    already_connected, duplicate_module, no_input_port, no_output_port, not_connected,
    refused_config, unknown_module, unknown_module_type, Refusal,
};
use crate::invention::edits::{build_failed, graph_refusal, write_built, EditedCandidate};
use crate::invention::edits::{only_presentation, refuse_mixed};
use crate::invention::publish::{count_only_swap, edge, BuiltModule, CancelCause, GraphChange};
use crate::invention::runtime::GraphCommandError;
use crate::rpc::{
    check_edit_batch, ApplyEditsReport, EditFailure, RpcError, StructuralEdit, SwappedModule,
};
use crate::RuntimeConnectionInfo;

/// What building an `add_module`'s or a `swap_module`'s module came to,
/// kept until its edit's turn so a refusal names the first edit that
/// cannot apply.
pub(super) type Build = Option<Result<BuiltModule, Refusal>>;

impl RenderEngine {
    /// Applies `edits` to the loaded graph as one change, in order, or
    /// refuses them all, naming the first edit that cannot apply.
    ///
    /// The checks are those of `ApplyEdits`: an `add_module` id must not
    /// name a module that exists at that point in the batch, and its type
    /// and config must build; a `remove_module` id must name one, and so
    /// must a `swap_module`'s, whose type and config must build; a
    /// `connect` must name existing modules and ports and a connection not
    /// yet made, a `disconnect` existing modules and a connection that is;
    /// a `set_control` must name an existing module, a control it has and
    /// a value it takes; a `move_modules` or `name_modules` must name
    /// existing modules. Such a refusal carries the edit's index, op and
    /// reason. A batch too large, or one that mixes a move inside a
    /// development with other edits, is refused whole, with no edit detail.
    ///
    /// A `set_control` sets the control's starting value, as the daemon's
    /// does: a module the batch adds or rebuilds is built with it, a module
    /// that survives is written right after the change commits, and the
    /// render's retained document holds it in the module's config. The
    /// report names each control written and gives each written module's
    /// config as that document now has it, for a host that keeps its own
    /// copy of the document; a write that passed every check but failed
    /// when made is listed in `controls_failed`, the batch committed.
    ///
    /// It plans nothing beyond the change: the report's structural part
    /// is left empty and the document's layout and names as they were (see
    /// [`Self::apply_edits_planned`], which does both as the daemon does).
    pub fn apply_edits(&self, edits: &[StructuralEdit]) -> Result<RenderEditsReport, RpcError> {
        self.apply_batch(edits, false)
    }

    /// [`Self::apply_edits`], `planned` or not (see
    /// [`Self::apply_edits_planned`]).
    pub(super) fn apply_batch(
        &self,
        edits: &[StructuralEdit],
        planned: bool,
    ) -> Result<RenderEditsReport, RpcError> {
        if only_presentation(edits) {
            return self.present(edits, planned);
        }
        refuse_mixed(edits, false)?;
        check_edit_batch(edits)?;
        // Timed writes that applied are recorded before the batch's.
        self.settle_timed_writes();
        check_names(edits)?;
        let graph = self.loaded().map_err(RpcError::from)?;
        let writes = (edits.iter()).any(|edit| matches!(edit, StructuralEdit::SetControl { .. }));
        let checked = self.checked_batch(edits, planned)?;
        // Planned against the graph as it is, before the change.
        let structure = match (&checked, planned) {
            (Some(checked), true) => Some(self.plan(checked.whole(), edits.len())?),
            _ => None,
        };
        let candidate = checked.as_ref().map(|checked| &checked.candidate);
        let mut built = self.build_added(edits, candidate.filter(|_| writes))?;
        let mut failure = None;
        let mut swapped = Vec::new();
        let carries = self.carries(edits, &built);
        let committed = self.edit(graph, |change| {
            apply_all(
                change,
                (edits, &carries),
                &mut built,
                &mut swapped,
                &mut failure,
            )
        });
        // A module built for an edit that never got its turn drops here,
        // after the graph's lock.
        drop(built);
        match (committed, failure) {
            (Ok(mut committed), _) => {
                // A batch committed cancels a timed edit waiting, even one
                // that changes no structure, as a live batch's commit does.
                (graph.lock().unwrap()).cancel_offline_edit(|| CancelCause::Commit);
                let contested = std::mem::take(&mut committed.contested);
                let carried = std::mem::take(&mut committed.carried);
                let warnings = std::mem::take(&mut committed.warnings);
                self.follow_up(committed);
                let mut report = match checked {
                    Some(checked) if writes => {
                        self.commit_writes(edits, (checked, &carried), &contested)
                    }
                    Some(checked) => {
                        self.retain(checked.into_whole().document);
                        RenderEditsReport::default()
                    }
                    None => RenderEditsReport::default(),
                };
                if let Some(structure) = structure {
                    report.batch = ApplyEditsReport {
                        controls_written: report.batch.controls_written,
                        controls_failed: report.batch.controls_failed,
                        ..structure
                    };
                }
                report.batch.edit_count = edits.len();
                report.batch.swapped = swapped;
                report.batch.carried = carried;
                report.batch.warnings = warnings;
                Ok(report)
            }
            (Err(error), failure) => Err(batch_refusal(error, failure)),
        }
    }

    /// Builds each added or swapped-in module from its config, in batch
    /// order, before the graph is touched. A build that fails is kept, to
    /// refuse its edit in its turn. With `candidate`, the batch checked
    /// with its control writes, the last `add_module` or `swap_module` of
    /// each module the batch leaves is built from the candidate's config
    /// and given the batch's writes, as the daemon builds it; a write it
    /// refuses refuses the batch.
    pub(super) fn build_added(
        &self,
        edits: &[StructuralEdit],
        candidate: Option<&EditedCandidate>,
    ) -> Result<Vec<Build>, RpcError> {
        let mut builds = Vec::with_capacity(edits.len());
        for (index, edit) in edits.iter().enumerate() {
            let Some((id, module_type, config)) = builds_module(edit) else {
                builds.push(None);
                continue;
            };
            let last = !(edits[index + 1..].iter())
                .any(|later| builds_module(later).is_some_and(|(again, ..)| again == id));
            let authored = candidate.filter(|_| last).and_then(|candidate| {
                (candidate.document.modules.iter()).find(|spec| spec.id == id)
            });
            let config = authored.map_or(config, |spec| &spec.config);
            let built =
                GraphChange::build(&self.registry, self.sample_rate, id, module_type, config);
            let mut built = built.map_err(|error| match error {
                GraphCommandError::UnknownModuleType(_) => unknown_module_type(module_type),
                GraphCommandError::ModuleBuildFailed(reason) => {
                    // The factory's reason, without the id
                    // `GraphChange::build` puts before it.
                    let prefix = format!("module '{id}': ");
                    let reason = reason.strip_prefix(&prefix).unwrap_or(&reason);
                    refused_config(id, module_type, reason)
                }
                other => refused_config(id, module_type, &other.to_string()),
            });
            if let (Some(candidate), Some(_), Ok(module)) = (candidate, authored, &mut built) {
                write_built(module, id, candidate)?;
            }
            builds.push(Some(built));
        }
        Ok(builds)
    }
}

impl RenderEngine {
    /// Which of `edits` are swaps, built as `built`, that change the voice
    /// count alone of the running module they replace, as a reload's plan
    /// finds them (see `crate::invention::reload::count_only`): those take
    /// over the instance they replace. Only a module's last build in the
    /// batch, of one running before it, can.
    pub(super) fn carries(&self, edits: &[StructuralEdit], built: &[Build]) -> Vec<bool> {
        let state = self.state.lock().unwrap();
        let carries = |index: usize, edit: &StructuralEdit| {
            let StructuralEdit::SwapModule {
                id, module_type, ..
            } = edit
            else {
                return false;
            };
            let touched_before = edits[..index].iter().any(|earlier| match earlier {
                StructuralEdit::AddModule { id: other, .. }
                | StructuralEdit::RemoveModule { id: other }
                | StructuralEdit::SwapModule { id: other, .. } => other == id,
                _ => false,
            });
            let Some(Some(Ok(module))) = built.get(index) else {
                return false;
            };
            !touched_before
                && module.info.module_type == *module_type
                && count_only_swap(&self.registry, state.modules.get(id), module)
        };
        edits
            .iter()
            .enumerate()
            .map(|(index, edit)| carries(index, edit))
            .collect()
    }
}

/// Refuses the first edit whose names or positions cannot be used, with
/// its index, as the daemon checks each edit before applying any.
pub(super) fn check_names(edits: &[StructuralEdit]) -> Result<(), RpcError> {
    for (index, edit) in edits.iter().enumerate() {
        edit.check_names(index).map_err(RpcError::invalid_edit)?;
    }
    Ok(())
}

/// Makes every edit of the batch in `change`, in order, with `built`, what
/// building each one's module came to, recording in `swapped` what each
/// swap removed and in `failure` the first edit that cannot apply.
pub(super) fn apply_all(
    change: &mut GraphChange,
    (edits, carries): (&[StructuralEdit], &[bool]),
    built: &mut [Build],
    swapped: &mut Vec<SwappedModule>,
    failure: &mut Option<EditFailure>,
) -> Result<(), GraphCommandError> {
    for (index, edit) in edits.iter().enumerate() {
        let carry = carries.get(index).copied().unwrap_or(false);
        let made = apply_one(change, (index, edit, carry), &mut built[index], swapped);
        if let Err(Refusal(reason, message)) = made {
            *failure = Some(EditFailure::new(index, edit.op(), reason, message.clone()));
            return Err(GraphCommandError::ControlError(message));
        }
    }
    Ok(())
}

/// The refusal of a batch whose change failed with `error`: the edit that
/// could not apply, when `failure` names one.
pub(super) fn batch_refusal(error: GraphCommandError, failure: Option<EditFailure>) -> RpcError {
    match (error, failure) {
        (_, Some(failure)) => RpcError::invalid_edit(failure),
        // A schedule the batch leaves unable to resolve, as building the
        // edited invention refuses it in the daemon.
        (GraphCommandError::ModuleBuildFailed(reason), None) => {
            build_failed("does not build", reason)
        }
        (error, None) => graph_refusal(error),
    }
}

/// The id, type and config of the module `edit` builds, if it builds one:
/// an `add_module` or a `swap_module`.
pub(super) fn builds_module(edit: &StructuralEdit) -> Option<(&str, &str, &serde_json::Value)> {
    match edit {
        StructuralEdit::AddModule {
            id,
            module_type,
            config,
            ..
        }
        | StructuralEdit::SwapModule {
            id,
            module_type,
            config,
        } => Some((id, module_type, config)),
        _ => None,
    }
}

/// Makes `edit`, the batch's edit at `index`, in `change`, with `built`,
/// what building its module came to, checking in the order `ApplyEdits`
/// does, and records in `swapped` what a swap removed. A swap that `carry`
/// marks takes over the running instance (see [`RenderEngine::carries`]).
/// The change is dropped whole when any edit fails.
fn apply_one(
    change: &mut GraphChange,
    (index, edit, carry): (usize, &StructuralEdit, bool),
    built: &mut Build,
    swapped: &mut Vec<SwappedModule>,
) -> Result<(), Refusal> {
    match edit {
        StructuralEdit::AddModule { id, .. } => {
            if change.contains(id) {
                return Err(duplicate_module(id));
            }
            let module = built
                .take()
                .expect("each added module is built before the change")?;
            change.upsert(id, module);
        }
        StructuralEdit::RemoveModule { id } => {
            if !change.contains(id) {
                return Err(unknown_module(id));
            }
            change.remove(id);
        }
        StructuralEdit::SwapModule { id, .. } => {
            if !change.contains(id) {
                return Err(unknown_module(id));
            }
            let module = built
                .take()
                .expect("each swapped-in module is built before the change")?;
            let removed =
                change
                    .swap(id, module, carry)
                    .into_iter()
                    .map(|wire| RuntimeConnectionInfo {
                        from: wire.from_module,
                        from_port: wire.from_port,
                        to: wire.to_module,
                        to_port: wire.to_port,
                    });
            swapped.push(SwappedModule {
                edit_index: index,
                module_id: id.clone(),
                connections_removed: removed.collect(),
            });
        }
        StructuralEdit::Connect {
            from,
            from_port,
            to,
            to_port,
        } => {
            let source = change.ports(from).ok_or_else(|| unknown_module(from))?;
            if !source.outputs.contains(from_port) {
                return Err(no_output_port(from, from_port, &source.outputs));
            }
            let dest = change.ports(to).ok_or_else(|| unknown_module(to))?;
            if !dest.inputs.contains(to_port) {
                return Err(no_input_port(to, to_port, &dest.inputs));
            }
            let wire = edge(from, from_port, to, to_port);
            if change.has_edge(&wire) {
                return Err(already_connected(from, from_port, to, to_port));
            }
            // Both ends and their ports were checked above.
            change
                .connect(wire)
                .expect("a connection between checked ports");
        }
        StructuralEdit::Disconnect {
            from,
            from_port,
            to,
            to_port,
        } => {
            for id in [from, to] {
                if !change.contains(id) {
                    return Err(unknown_module(id));
                }
            }
            let wire = edge(from, from_port, to, to_port);
            if !change.has_edge(&wire) {
                return Err(not_connected(from, from_port, to, to_port));
            }
            change.disconnect(wire);
        }
        // Checked with the candidate, and written once the change commits
        // or as its module was built.
        StructuralEdit::SetControl { .. } => {}
        // The document's alone: each module named must exist here.
        StructuralEdit::MoveModules { positions, .. } => {
            if let Some(id) = positions.keys().find(|id| !change.contains(id)) {
                return Err(unknown_module(id));
            }
        }
        StructuralEdit::NameModules { names } => {
            if let Some(id) = names.keys().find(|id| !change.contains(id)) {
                return Err(unknown_module(id));
            }
        }
    }
    Ok(())
}
