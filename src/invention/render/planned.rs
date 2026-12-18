//! A batch on an offline render planned as the daemon plans one, and the
//! daemon's edit of a document the render is handed.
//!
//! [`RenderEngine::apply_edits`] makes a batch's change and nothing more,
//! so it can run between renders. [`RenderEngine::apply_edits_planned`]
//! also does what the daemon's batch does around its change, at the cost
//! of a copy of the document and a plan: its report says what the batch
//! added, removed, rebuilt and rewired, from the daemon's own plan, and
//! the render retains the batch's document, moves and names included.
//! [`RenderEngine::edited_document`] makes the daemon's edit of any
//! document whose modules the render holds, changing nothing, and
//! [`RenderEngine::edited_unbuilt`] makes it with no module built.

use super::{RenderEditsReport, RenderEngine};
use crate::invention::authored_document;
use crate::invention::edits::refusals::{unknown_module, Refusal};
use crate::invention::edits::{
    check_offline, edit_unbuilt, only_presentation, plan_edits, refuse_development_moves,
    refuse_mixed, report_for, EditedCandidate,
};
use crate::rpc::{
    check_edit_batch, ApplyEditsReport, EditFailure, RpcError, RpcErrorCode, StructuralEdit,
};
use crate::Invention;

impl RenderEngine {
    /// [`Self::apply_edits`], with the report and the document the
    /// daemon's batch gives: the report's structural part (`added`,
    /// `removed`, `rebuilt`, the connections added and removed, and how
    /// many modules it left untouched) planned from the graph to the
    /// batch's document as the daemon plans it, and that document
    /// retained, as the daemon retains it: its moves and names, an added
    /// module's name included, and its modules in the daemon's order. A
    /// batch of `move_modules` and `name_modules` alone changes that
    /// document's layout and names and nothing else, and leaves every module
    /// untouched.
    ///
    /// It copies the document and plans the change on the calling thread,
    /// so it is for a host thread that may take that time, never one that
    /// renders. Refused as [`Self::apply_edits`] is, and also, with nothing
    /// changed, when the plan would touch a module no edit names (the
    /// graph changed apart from the document).
    pub fn apply_edits_planned(
        &self,
        edits: &[StructuralEdit],
    ) -> Result<RenderEditsReport, RpcError> {
        self.apply_batch(edits, true)
    }

    /// `document` with `edits` applied in order, as the daemon applies a
    /// batch to its retained document, checked against this render's
    /// modules, controls, registry and developments: an edit naming a
    /// module the document lacks, or one the render cannot describe, is
    /// refused as the daemon refuses it. Refused whole as
    /// [`Self::apply_edits`] refuses a batch, and a move inside a
    /// development as the render refuses it. Changes nothing, here or in
    /// the render.
    pub fn edited_document(
        &self,
        document: &Invention,
        edits: &[StructuralEdit],
    ) -> Result<Invention, RpcError> {
        self.check_presentation(edits)?;
        let candidate = check_offline(document, edits, self.graph_facts())?;
        Ok(candidate.document)
    }

    /// `document` with `edits` applied in order as [`Self::edited_document`]
    /// applies and checks them, except that a module the batch adds or
    /// swaps in that does not build (it plays a recording this engine was
    /// not given, say) is taken on trust instead of refusing the batch, so
    /// a host can learn what the document the batch would leave needs.
    ///
    /// Where every such module builds, this is [`Self::edited_document`],
    /// refusals included. A module on trust has every port its wires name
    /// and its config unchecked, so this keeps a wire the checked edit
    /// would drop: one to a port the module, once it builds, turns out to
    /// lack. Writes to a module on trust are kept as sent: not clamped,
    /// not respelled as the option they name, not mapped from a part to
    /// the whole it makes. While any module is on trust, a write another
    /// module refuses is kept as well, since it may be refused only for
    /// naming that module (a schedule's target). So it is no substitute
    /// for the checked edit.
    /// Changes nothing, here or in the render.
    pub fn edited_unbuilt(
        &self,
        document: &Invention,
        edits: &[StructuralEdit],
    ) -> Result<Invention, RpcError> {
        self.check_presentation(edits)?;
        let candidate = edit_unbuilt(document, edits, self.graph_facts())?;
        Ok(candidate.document)
    }

    /// A batch's refusals before its edits are tried: the size and each
    /// edit's names first for one of moves and names alone, as the daemon
    /// checks it, then a move inside a development; a mixed batch with one
    /// is refused whole.
    fn check_presentation(&self, edits: &[StructuralEdit]) -> Result<(), RpcError> {
        if !only_presentation(edits) {
            return refuse_mixed(edits, false);
        }
        check_edit_batch(edits)?;
        super::batch::check_names(edits)?;
        let state = self.state.lock().unwrap();
        refuse_development_moves(edits, state.developments.loaded())
    }

    /// A batch of `move_modules` and `name_modules` alone: checked, then,
    /// when `planned`, made in the retained document. It builds nothing and
    /// changes no module.
    pub(super) fn present(
        &self,
        edits: &[StructuralEdit],
        planned: bool,
    ) -> Result<RenderEditsReport, RpcError> {
        self.check_presentation(edits)?;
        self.settle_timed_writes();
        let mut state = self.state.lock().unwrap();
        let untouched = state.modules.len();
        let document = state.document.as_mut().ok_or_else(|| {
            RpcError::new(
                RpcErrorCode::Unsupported,
                "the render keeps no authored document to edit; nothing was applied",
            )
        })?;
        // Every module checked before any is moved or named: all or none.
        for (index, edit) in edits.iter().enumerate() {
            let missing = match edit {
                StructuralEdit::MoveModules { positions, .. } => {
                    positions.keys().find(|id| !has_module(document, id))
                }
                StructuralEdit::NameModules { names } => {
                    names.keys().find(|id| !has_module(document, id))
                }
                _ => None,
            };
            if let Some(id) = missing {
                let Refusal(reason, message) = unknown_module(id);
                let failure = EditFailure::new(index, edit.op(), reason, message);
                return Err(RpcError::invalid_edit(failure));
            }
        }
        let mut report = RenderEditsReport::default();
        report.batch.edit_count = edits.len();
        if !planned {
            return Ok(report);
        }
        for edit in edits {
            match edit {
                StructuralEdit::MoveModules { positions, .. } => {
                    for (id, position) in positions {
                        authored_document::place_module(document, id, *position);
                    }
                }
                StructuralEdit::NameModules { names } => {
                    for (id, name) in names {
                        authored_document::name_module(document, id, name.clone());
                    }
                }
                _ => {}
            }
        }
        report.batch.untouched = untouched;
        Ok(report)
    }

    /// The structural part of a batch's report, planned from the graph as
    /// it is to `candidate`, the batch's document, as the daemon plans it;
    /// refused when the plan would touch a module no edit names.
    pub(super) fn plan(
        &self,
        candidate: &EditedCandidate,
        edit_count: usize,
    ) -> Result<ApplyEditsReport, RpcError> {
        let state = self.state.lock().unwrap();
        let plan = plan_edits(&state, candidate, &self.registry)?;
        Ok(report_for(&plan, edit_count))
    }

    /// Retains `document`, the batch's, once its change committed, as the
    /// daemon retains its batch's document.
    pub(super) fn retain(&self, document: Invention) {
        self.state.lock().unwrap().document = Some(document);
    }
}

fn has_module(document: &Invention, id: &str) -> bool {
    document.modules.iter().any(|spec| spec.id == id)
}
