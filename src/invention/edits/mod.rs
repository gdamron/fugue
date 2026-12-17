//! Candidate documents for atomic edit batches.
//!
//! An `ApplyEdits` batch is first applied to a copy of the retained authored
//! document, never to the running graph. [`apply_to_candidate`] is that
//! step: a pure function from (document, runtime facts, edits) to the
//! candidate document, or to the first edit that cannot apply. Nothing about
//! the running invention changes here; validating, planning and publishing
//! the candidate come after.
//!
//! The facts the edits are checked against (which ports a module has, which
//! controls it exposes and their kinds) come through [`EditFacts`], so the
//! live runtime and a test fake plug in the same way. The candidate is
//! written with the same helpers the runtime uses for single edits
//! ([`authored_document`]), so a candidate saves identically to the document
//! the equivalent single commands would leave behind.
//!
//! `RunningInvention::apply_edits` (in `apply`) runs the whole batch on a
//! running invention: the candidate, then validation, planning, preparation
//! and one publication. See `docs/apply-edits.md` for the contract a client
//! sees.
//!
//! [`authored_document`]: super::authored_document

mod apply;
pub(crate) use apply::{
    borrowed, build_failed, check_offline, graph_refusal, only_presentation, plan_edits,
    refuse_development_moves, refuse_mixed, report_for, saved_in, write_built, GraphFacts,
};
mod candidate;
pub(crate) mod refusals;
#[cfg(test)]
mod tests;
mod unbuilt;
pub(crate) use unbuilt::edit_unbuilt;

use std::collections::{BTreeMap, BTreeSet};

use crate::invention::format::Invention;
use crate::module_config::ConfigKey;
use crate::rpc::{ControlWrite, EditFailure, StructuralEdit};
use crate::{ControlKind, ControlSurface, ControlValue, GraphModule};

/// What a batch needs to know about one module: its ports and its controls.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ModuleFacts {
    pub(crate) inputs: Vec<String>,
    pub(crate) outputs: Vec<String>,
    /// Control keys and the kind each value is coerced to.
    pub(crate) controls: BTreeMap<String, ControlKind>,
}

impl ModuleFacts {
    /// Reads the facts from a built module and its control surface.
    pub(crate) fn from_instance(
        module: &GraphModule,
        surface: Option<&dyn ControlSurface>,
    ) -> Self {
        let module = module.module();
        Self {
            inputs: module
                .inputs()
                .iter()
                .map(|port| port.to_string())
                .collect(),
            outputs: module
                .outputs()
                .iter()
                .map(|port| port.to_string())
                .collect(),
            controls: surface
                .map(|surface| {
                    surface
                        .controls()
                        .into_iter()
                        .map(|meta| (meta.key, meta.kind))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// The runtime facts a batch is checked against.
///
/// Existence is decided by the candidate document; these facts answer what
/// a module that exists can do. The live runtime implements this over its
/// running modules and its current registry; tests use a fake.
pub(crate) trait EditFacts {
    /// Facts for a module in the document the batch started from, or `None`
    /// when no such module is running.
    fn module(&self, id: &str) -> Option<ModuleFacts>;

    /// Whether `module_type` can be built by the running invention.
    fn has_type(&self, module_type: &str) -> bool;

    /// Facts for a module `add_module` would build as `id` from this type
    /// and config, or the reason the type refuses the config. Only called
    /// for types [`Self::has_type`] accepts.
    ///
    /// An implementation may keep what it built for `id`, to reuse it when
    /// the batch commits. If it does:
    ///
    /// - The latest `describe` for an id supersedes any earlier one in the
    ///   batch, and [`Self::forget`] drops it when a later edit removes the
    ///   module. The candidate's own facts for added modules behave the same
    ///   way.
    /// - It was built from the config as sent. A later `set_control` in the
    ///   batch changes the candidate's config, so the commit builds every
    ///   added or replaced module from its final candidate config, and
    ///   reuses a kept instance only when that config is unchanged since it
    ///   was built.
    fn describe(
        &mut self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<ModuleFacts, String>;

    /// The config keys `module_type` declares, which name what a write
    /// replaces (see [`ConfigKey::replacing`]); none by default.
    fn config_keys(&self, _module_type: &str) -> &'static [ConfigKey] {
        &[]
    }

    /// Whether control `key` of a module of `module_type` loads the audio
    /// it names, as its declaration has it (see
    /// `audio_assets::AudioControls`); by the key's shape by default.
    fn names_audio(&self, _module_type: &str, key: &str) -> bool {
        crate::invention::audio_assets::is_asset_control(key)
    }

    /// Called when `remove_module` removes `id` after an earlier
    /// [`Self::describe`] in this batch built it, and when `swap_module`
    /// replaces `id`: drop anything kept for it.
    fn forget(&mut self, _id: &str) {}

    /// The controls a running module lists as authored, that is, as the
    /// module its writes are checked on (see [`Self::write_control`]) has
    /// them, or `None` to use [`Self::module`]'s.
    fn authored_controls(&mut self, _id: &str) -> Option<BTreeMap<String, ControlKind>> {
        None
    }

    /// Checks a `set_control` write, already coerced to its control's kind,
    /// on the module as the batch has it at this point, making it there when
    /// the edits after it could see what it changed: a count that adds or
    /// removes controls, say.
    /// Returns the controls the module lists afterwards, or `None` when the
    /// implementation keeps no control state; the reason the module's setter
    /// refuses the value otherwise. `modules` are the candidate's module ids
    /// at this edit, for checks that depend on the rest of the graph (a
    /// schedule's targets). Nothing running changes.
    fn write_control(
        &mut self,
        _id: &str,
        _key: &str,
        _value: &ControlValue,
        _modules: &[&str],
    ) -> Result<Option<BTreeMap<String, ControlKind>>, String> {
        Ok(None)
    }

    /// Whether `key` names one of module `id`'s event controls as the batch
    /// has the module: a write to one fires and is never authored. None by
    /// default.
    fn is_event(&self, _id: &str, _key: &str) -> bool {
        false
    }

    /// Whether `key` names one of module `id`'s whole-number controls as
    /// the batch has the module, which reads number text exactly (see
    /// `exact_number`). None by default.
    fn is_whole(&self, _id: &str, _key: &str) -> bool {
        false
    }

    /// The write a write of `value` to `key` of module `id` is, when `key`
    /// is a part of another control, as the batch has the module so far
    /// (see `ControlSurface::whole_write`). None by default.
    fn whole_write(
        &mut self,
        _id: &str,
        _key: &str,
        _value: &ControlValue,
    ) -> Option<Result<(String, ControlValue), String>> {
        None
    }

    /// The range a number written to `key` of module `id` is held within,
    /// as the batch has the module (see `ControlSurface::held_range`).
    /// None by default.
    fn held_range(&mut self, _id: &str, _key: &str) -> Option<(f32, f32)> {
        None
    }
}

/// One `set_control` edit's authored write, tagged with the edit that made
/// it so a refusal at commit time can name that edit.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CandidateWrite {
    /// The `set_control` edit's position in the batch.
    pub(crate) edit_index: usize,
    /// The write, carrying the value as coerced to the control's kind.
    pub(crate) write: ControlWrite,
    /// Whether the control written loads the audio its value names.
    pub(crate) asset: bool,
    /// Whether the control written is an event, which holds no state for
    /// the document to author.
    pub(crate) event: bool,
    /// Whether the number written lay outside the range its control holds,
    /// so the write carries the nearer limit.
    pub(crate) clamped: bool,
}

/// A batch applied to a copy of the authored document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EditedCandidate {
    /// The authored document with every edit applied, in order.
    pub(crate) document: Invention,
    /// One authored write per `set_control` edit, in batch order, for
    /// modules that exist after the batch. A later `remove_module` drops the
    /// writes made to the module before it, so a write never outlives the
    /// instance it was aimed at; a module added again starts from its new
    /// config. The commit checks each write against the module's own rules
    /// before publishing, and refuses a write the module would refuse as
    /// `invalid_control_value` at its `edit_index`.
    pub(crate) control_writes: Vec<CandidateWrite>,
    /// Every module id an edit names, as a module or as a connection
    /// endpoint. A commit must not touch a module outside this set.
    pub(crate) named_modules: BTreeSet<String>,
    /// Ids that existed before the batch, were removed by it and added
    /// again, or swapped. Each is rebuilt, reported as rebuilt, even when
    /// its type and config came back identical, which a diff of the
    /// documents cannot see. It gets a fresh instance unless the commit
    /// carries it, which only one in `carries` may.
    pub(crate) replaced: BTreeSet<String>,
    /// The ids in `replaced` whose only edit that builds or removes them is one
    /// `swap_module` changing their voice count alone: the only ones a commit
    /// may carry, taking over the running instance's voices, when no later
    /// write to it, or in a timed batch no write at all, changes its config. A
    /// remove and add, a second swap, or a swap that changes anything else
    /// starts the module fresh, whatever the net change.
    pub(crate) carries: BTreeSet<String>,
    /// The presentation changes the batch made, in order: its moves and
    /// names, and each removed module unplaced and unnamed. Made again on
    /// the retained document as the batch commits, which a move or a name
    /// since may have changed (see [`Invention::carry_presentation`]).
    pub(crate) presentation: crate::invention::names::PresentationChanges,
    /// Each `swap_module` edit, in batch order, with the connections it
    /// removed, as the report lists them.
    pub(crate) swaps: Vec<crate::rpc::SwappedModule>,
}

impl EditedCandidate {
    /// The controls the batch wrote, one per (module, key), each carrying
    /// the last write's value and edit index, in first-written order. This
    /// is what a commit applies, announces (one `ControlChanged` each) and
    /// lists in `ApplyEditsReport::controls_written`.
    pub(crate) fn final_writes(&self) -> Vec<&CandidateWrite> {
        let mut finals: Vec<&CandidateWrite> = Vec::new();
        for candidate in &self.control_writes {
            let write = &candidate.write;
            match finals.iter_mut().find(|earlier| {
                earlier.write.module_id == write.module_id && earlier.write.key == write.key
            }) {
                Some(earlier) => *earlier = candidate,
                None => finals.push(candidate),
            }
        }
        finals
    }

    /// Whether `candidate` is to be written again into its module's
    /// document entry and stored config as the batch commits: a stateful
    /// write to a module the batch swapped after writing it, keeping the
    /// writes (a count-only swap does). That entry is the swap's config,
    /// which lacks the writes before it; every stateful write to the
    /// module is made again in batch order, so the last one stands.
    pub(crate) fn kept_across_swap(&self, candidate: &CandidateWrite) -> bool {
        let module = &candidate.write.module_id;
        let kept = |swap: &crate::rpc::SwappedModule| {
            (self.control_writes.iter()).any(|earlier| {
                !earlier.event
                    && earlier.write.module_id == *module
                    && earlier.edit_index < swap.edit_index
            })
        };
        !candidate.event
            && self
                .swaps
                .iter()
                .any(|swap| swap.module_id == *module && kept(swap))
    }
}

/// Applies `edits` in order to a copy of `document`, the retained authored
/// document with its connections (see `RuntimeState::document`).
///
/// Returns the candidate, or the first edit that cannot apply, with its
/// index and reason. The batch size is the caller's to check first (see
/// [`check_edit_batch`](crate::rpc::check_edit_batch)).
pub(crate) fn apply_to_candidate(
    document: &Invention,
    edits: &[StructuralEdit],
    facts: &mut impl EditFacts,
) -> Result<EditedCandidate, EditFailure> {
    let mut candidate = candidate::Candidate::new(document.clone(), edits, facts);
    for (index, edit) in edits.iter().enumerate() {
        edit.check_names(index)?;
        candidate
            .apply(index, edit)
            .map_err(|refusal| EditFailure::new(index, edit.op(), refusal.0, refusal.1))?;
    }
    Ok(candidate.finish())
}
