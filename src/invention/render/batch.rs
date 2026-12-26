//! A batch of edits on an offline render, applied as one change or refused
//! with nothing changed (see [`RenderEngine::apply_edits`]).
//!
//! Modules are built first, outside the graph's lock; then every graph edit
//! goes into one [`GraphChange`], which commits whole or not at all (see
//! [`edit_offline`](crate::invention::publish::edit_offline)). The checks,
//! their order and the words of their refusals are the daemon's (see
//! [`checks`](crate::invention::edits::checks)). `batch_writes` checks
//! and makes the `set_control` edits, and `planned` the ones that only
//! place or name modules.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use super::batch_writes::CheckedBatch;
use super::{RenderEditsReport, RenderEngine};
use crate::invention::edits::checks::{
    check_connect, check_disconnect, check_exists, check_new, EditedGraph,
};
use crate::invention::edits::refusals::{
    refused_config, unknown_module, unknown_module_type, Refusal,
};
use crate::invention::edits::{
    build_failed, graph_refusal, only_presentation, refuse_mixed, write_built, EditedCandidate,
};
use crate::invention::graph::SignalGraph;
use crate::invention::publish::{count_only_swap, edge, BuiltModule, CancelCause, GraphChange};
use crate::invention::runtime::GraphCommandError;
use crate::invention::shown_controls::ShownControl;
use crate::rpc::{
    check_edit_batch, ApplyEditsReport, EditFailure, RpcError, StructuralEdit, SwappedModule,
};
use crate::RuntimeConnectionInfo;

/// What building an `add_module`'s or a `swap_module`'s module came to,
/// kept until its edit's turn so a refusal names the first edit that
/// cannot apply.
pub(super) type Build = Option<Result<BuiltModule, Refusal>>;

/// A batch checked and built, to make now or queue.
pub(super) struct PreparedBatch<'a> {
    pub(super) graph: &'a Arc<Mutex<SignalGraph>>,
    pub(super) checked: CheckedBatch,
    /// The structural part of its report; empty unless it is planned.
    structure: ApplyEditsReport,
    pub(super) run: BatchRun<'a>,
}

/// A batch being made in one change, and what came of it.
pub(super) struct BatchRun<'a> {
    edits: &'a [StructuralEdit],
    /// What building each edit's module came to; taken in its turn.
    built: Vec<Build>,
    /// Which edits are swaps that take over the running instance (see
    /// [`RenderEngine::carries`]).
    carries: Vec<bool>,
    /// What each swap removed.
    swapped: Vec<SwappedModule>,
    /// The first edit that could not apply.
    failure: Option<EditFailure>,
}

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
    /// reason.
    ///
    /// A batch too large, or one that mixes a move inside a
    /// development with other edits, is refused whole, with no edit detail;
    /// so is one that leaves a schedule unable to resolve, with the scheduler
    /// and the reason.
    ///
    /// A `set_control` sets the control's starting value, as the daemon's
    /// does: a module the batch adds or rebuilds is built with it, a module
    /// that survives is written right after the change commits, and the
    /// render's retained document holds it in the module's config. A write
    /// that passed every check but failed when made is listed in the
    /// report's `controls_failed`, the batch committed.
    ///
    /// It plans nothing beyond the change, so it can run between renders:
    /// the report's structural part (`added`, `removed`, `rebuilt` and the
    /// counts) is left empty, and the document's layout and names as they
    /// were. [`Self::apply_edits_planned`] does both, as the daemon does.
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
        let PreparedBatch {
            graph,
            checked,
            structure,
            mut run,
        } = self.prepare_batch(edits, planned)?;
        let committed = self.edit(graph, |change| run.apply(change));
        let (swapped, failure) = run.finish();
        let mut committed = committed.map_err(|error| batch_refusal(error, failure))?;
        // A batch committed cancels a timed edit waiting, even one that
        // changes no structure, as a live batch's commit does.
        (graph.lock().unwrap()).cancel_offline_edit(|| CancelCause::Commit);
        let contested = std::mem::take(&mut committed.contested);
        let carried = std::mem::take(&mut committed.carried);
        let warnings = std::mem::take(&mut committed.warnings);
        self.follow_up(committed);
        let mut report = match checked {
            CheckedBatch::Structure => RenderEditsReport::default(),
            CheckedBatch::Document(candidate) => {
                self.retain(candidate.document);
                RenderEditsReport::default()
            }
            CheckedBatch::Writes(writes) => self.commit_writes(edits, writes, &carried, &contested),
        };
        report.batch = ApplyEditsReport {
            edit_count: edits.len(),
            swapped,
            carried,
            warnings,
            controls_written: report.batch.controls_written,
            controls_failed: report.batch.controls_failed,
            ..structure
        };
        Ok(report)
    }

    /// Checks `edits`, whose size and mix are already checked, and builds
    /// their modules, changing nothing but to record what the last renders
    /// applied, as the daemon records its own before a batch. Untimed and
    /// timed batches alike, in one order, so each refuses the same edit
    /// first: names, the loaded graph, the edits with their control writes,
    /// the plan, then the builds, whose own refusals wait for their turn.
    pub(super) fn prepare_batch<'a>(
        &'a self,
        edits: &'a [StructuralEdit],
        planned: bool,
    ) -> Result<PreparedBatch<'a>, RpcError> {
        self.settle_timed_writes();
        check_names(edits)?;
        let graph = self.loaded().map_err(RpcError::from)?;
        let checked = self.checked_batch(edits, planned)?;
        // Planned against the graph as it is, before the change.
        let structure = match checked.candidate() {
            Some(candidate) if planned => self.plan(candidate, edits.len())?,
            _ => ApplyEditsReport::default(),
        };
        let built = self.build_added(edits, checked.writes())?;
        let carries = self.carries(edits, &built);
        Ok(PreparedBatch {
            graph,
            checked,
            structure,
            run: BatchRun::new(edits, built, carries),
        })
    }

    /// Builds each added or swapped-in module from its config, in batch
    /// order, before the graph is touched. A build that fails is kept, to
    /// refuse its edit in its turn. With `candidate`, the batch checked
    /// with its control writes, the last `add_module` or `swap_module` of
    /// each module the batch leaves is built from the candidate's config
    /// and given the batch's writes, as the daemon builds it; a write it
    /// refuses refuses the batch.
    fn build_added(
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
            let ranges = match (authored, candidate) {
                (Some(_), Some(candidate)) => candidate.document.ranges_of(id, module_type),
                _ => self.ranges_left(&edits[..index], id, module_type),
            };
            let spec = (id, module_type, config);
            let built = GraphChange::build_within(&self.registry, self.sample_rate, spec, &ranges);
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

    /// The entries narrowing module `id`, built anew as a `module_type`
    /// after the edits `before` it: none once one removed it or gave it
    /// another type, which forgets them.
    fn ranges_left(
        &self,
        before: &[StructuralEdit],
        id: &str,
        module_type: &str,
    ) -> Vec<ShownControl> {
        let forgets = |edit: &StructuralEdit| match edit {
            StructuralEdit::RemoveModule { id: removed } => removed == id,
            edit => builds_module(edit)
                .is_some_and(|(built, as_type, _)| built == id && as_type != module_type),
        };
        match before.iter().any(forgets) {
            true => Vec::new(),
            false => self.state.lock().unwrap().ranges_of(id, module_type),
        }
    }

    /// Which of `edits` are swaps, built as `built`, that change the voice
    /// count alone of the running module they replace, as a reload's plan
    /// finds them (see `crate::invention::reload::count_only`): those take
    /// over the instance they replace. Only a module's last build in the
    /// batch, of one running before it, can.
    fn carries(&self, edits: &[StructuralEdit], built: &[Build]) -> Vec<bool> {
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
/// its index. Every edit's are checked before any edit is, where the daemon
/// checks each edit's in its turn.
pub(super) fn check_names(edits: &[StructuralEdit]) -> Result<(), RpcError> {
    for (index, edit) in edits.iter().enumerate() {
        edit.check_names(index).map_err(RpcError::invalid_edit)?;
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

/// The modules `edits` add or swap in.
pub(super) fn built_ids(edits: &[StructuralEdit]) -> HashSet<&str> {
    let built = edits.iter().filter_map(builds_module);
    built.map(|(id, ..)| id).collect()
}

/// Refuses `edit`, one that places or names modules, when a module it
/// names does not `exist`; any other edit names none here.
pub(super) fn check_presented(
    edit: &StructuralEdit,
    exists: impl Fn(&str) -> bool,
) -> Result<(), Refusal> {
    let missing = match edit {
        StructuralEdit::MoveModules { positions, .. } => positions.keys().find(|id| !exists(id)),
        StructuralEdit::NameModules { names } => names.keys().find(|id| !exists(id)),
        _ => None,
    };
    missing.map_or(Ok(()), |id| Err(unknown_module(id)))
}

/// The id, type and config of the module `edit` builds, if it builds one:
/// an `add_module` or a `swap_module`.
fn builds_module(edit: &StructuralEdit) -> Option<(&str, &str, &serde_json::Value)> {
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

impl EditedGraph for GraphChange {
    fn has_module(&self, id: &str) -> bool {
        self.contains(id)
    }

    fn outputs(&self, id: &str) -> Result<Cow<'_, [String]>, Refusal> {
        let ports = self.ports(id).ok_or_else(|| unknown_module(id))?;
        Ok(Cow::Borrowed(&ports.outputs))
    }

    fn inputs(&self, id: &str) -> Result<Cow<'_, [String]>, Refusal> {
        let ports = self.ports(id).ok_or_else(|| unknown_module(id))?;
        Ok(Cow::Borrowed(&ports.inputs))
    }

    fn has_connection(&self, from: (&str, &str), to: (&str, &str)) -> bool {
        self.has_edge(from, to)
    }
}

impl<'a> BatchRun<'a> {
    fn new(edits: &'a [StructuralEdit], built: Vec<Build>, carries: Vec<bool>) -> Self {
        Self {
            edits,
            built,
            carries,
            swapped: Vec::new(),
            failure: None,
        }
    }

    /// Rebuilds afresh, taking over no running instance, each module swapped
    /// in that `rebuilt` names.
    pub(super) fn rebuild(&mut self, rebuilt: impl Fn(&str) -> bool) {
        for (carry, edit) in self.carries.iter_mut().zip(self.edits) {
            if let StructuralEdit::SwapModule { id, .. } = edit {
                *carry &= !rebuilt(id);
            }
        }
    }

    /// Makes every edit in `change`, in order, up to the first that cannot
    /// apply. `change` is dropped whole when one fails.
    pub(super) fn apply(&mut self, change: &mut GraphChange) -> Result<(), GraphCommandError> {
        for (index, edit) in self.edits.iter().enumerate() {
            if let Err(Refusal(reason, message)) = self.apply_one(change, index, edit) {
                self.failure = Some(EditFailure::new(index, edit.op(), reason, message.clone()));
                return Err(GraphCommandError::ControlError(message));
            }
        }
        Ok(())
    }

    /// What each swap removed, and the first edit that could not apply.
    /// Drops the modules built for edits that never got their turn, so call
    /// it off the graph's lock.
    pub(super) fn finish(self) -> (Vec<SwappedModule>, Option<EditFailure>) {
        (self.swapped, self.failure)
    }

    /// Makes `edit`, the batch's edit at `index`, checked against `change`
    /// as it stands, even when the batch was checked on its document first:
    /// an unplanned batch without control writes is checked nowhere else.
    fn apply_one(
        &mut self,
        change: &mut GraphChange,
        index: usize,
        edit: &StructuralEdit,
    ) -> Result<(), Refusal> {
        match edit {
            StructuralEdit::AddModule { id, .. } => {
                check_new(change, id)?;
                let module = self.take_built(index)?;
                change.upsert(id, module);
            }
            StructuralEdit::RemoveModule { id } => {
                check_exists(change, id)?;
                change.remove(id);
            }
            StructuralEdit::SwapModule { id, .. } => {
                check_exists(change, id)?;
                let module = self.take_built(index)?;
                let removed = change
                    .swap(id, module, self.carries[index])
                    .into_iter()
                    .map(|wire| RuntimeConnectionInfo {
                        from: wire.from_module,
                        from_port: wire.from_port,
                        to: wire.to_module,
                        to_port: wire.to_port,
                    });
                self.swapped.push(SwappedModule {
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
                check_connect(change, (from, from_port), (to, to_port))?;
                change
                    .connect(edge(from, from_port, to, to_port))
                    .expect("a connection between checked ports");
            }
            StructuralEdit::Disconnect {
                from,
                from_port,
                to,
                to_port,
            } => {
                check_disconnect(change, (from, from_port), (to, to_port))?;
                change.disconnect(edge(from, from_port, to, to_port));
            }
            // Checked with the candidate, and written once the change commits
            // or as its module was built.
            StructuralEdit::SetControl { .. } => {}
            // The document's alone: each module named must exist here.
            StructuralEdit::MoveModules { .. } | StructuralEdit::NameModules { .. } => {
                check_presented(edit, |id| change.contains(id))?;
            }
        }
        Ok(())
    }

    /// The module built for the edit at `index`, or why it did not build.
    fn take_built(&mut self, index: usize) -> Result<BuiltModule, Refusal> {
        self.built[index]
            .take()
            .expect("each module is built before the change")
    }
}
