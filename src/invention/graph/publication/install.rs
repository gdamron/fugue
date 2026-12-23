//! Installing a publication: the modules and derived state change places,
//! and what a surviving or rebuilt module was playing carries on.

use indexmap::IndexMap;

use super::Publication;
use crate::invention::development::rest::budget::WarmBudgetScope;
use crate::invention::graph::cables::{moved_to, Fresh, Previous};
use crate::invention::graph::SignalGraph;
use crate::invention::publish::CancelCause;
use crate::invention::runtime::ModuleInstance;
use crate::MAX_BLOCK;

impl SignalGraph {
    /// Installs `publication` in an offline render's graph in place, as the
    /// audio thread installs a live one (see [`Self::install`]), and counts
    /// the edit, so a payload resolved before it is refused as stale (see
    /// `declared::Checked`). Every pending request, watch, ramp and
    /// condition follows its module to its new index, or is refused
    /// ([`Refusal::TargetGone`](crate::control_request::Refusal)) when the
    /// edit removed or rebuilt it, as through a live install. First, what
    /// is due at this sample plays on the graph it replaces, as before a
    /// live install of an immediate edit, or of a timed one as it lands
    /// (`landing`). Returns `publication` holding what the install
    /// displaced, to drop off the graph's lock. Allocates: offline.
    pub(crate) fn install_offline(
        &mut self,
        publication: Box<Publication>,
        landing: bool,
    ) -> Box<Publication> {
        // What is queued for the generation it replaces is taken first, as
        // a live link takes what was queued ahead of an edit, so it maps
        // through the install with what already waits. A timed edit waiting
        // was prepared for the graph this replaces: it never lands.
        self.take_offline();
        self.cancel_offline_edit(|| CancelCause::Commit);
        let installed = self.requests.as_ref().map_or(0, |drain| drain.installed);
        let mut publication = self.play_before_offline_install(publication, landing);
        // Between blocks, voices a take-over adds are admitted against what
        // resting instances owe, and owe from the next block; landing, they
        // are admitted in the block's own budget.
        let warm_budget = (!landing).then(|| WarmBudgetScope::enter(self.warm_owed));
        self.install(&mut publication);
        if let Some(warm_budget) = warm_budget {
            self.warm_owed = self.warm_owed.saturating_add(warm_budget.admitted());
        }
        // The render's own generations: what was resolved against the
        // order just retired maps through its remap.
        self.remap_requests(installed + 1, Some((installed, &*publication)));
        // No publisher keeps an ordering here: a recompile in place (an
        // offline retarget, say) reads the modules' targets afresh.
        self.published = false;
        self.offline_edits += 1;
        if let Some(watch) = &mut self.end_watch {
            watch.refresh(&self.modules);
        }
        publication
    }

    /// Keeps the tails retired by the modules an install took out, from
    /// the previous map `publication` holds once swapped: removed and
    /// replaced instances, less what a rebuilt instance took over from one
    /// (voices moved into it count there), and vacant placeholders where
    /// survivors were, which count none. So each tail counts once and the
    /// graph's count never falls with an edit. Audio thread: one virtual
    /// call per previous module.
    fn keep_tails_retired(&mut self, previous: &Publication) {
        let gone: u64 = (previous.modules.values())
            .map(|instance| instance.module().tails_retired())
            .sum();
        self.tails_retired_gone += gone;
    }

    /// Swaps a prepared publication in. Afterwards `publication` holds the
    /// previous module map (with removed and replaced instances, and vacant
    /// placeholders where survivors were) and the previous derived state.
    /// Survivors keep their feedback carry and every input that stays
    /// unconnected, with any value written to it; added and rebuilt modules
    /// start from zero, though a rebuilt one may first take over what the
    /// instance it replaces was playing (see
    /// [`crate::Module::take_over`]), and then
    /// keeps that instance's feedback carry as a survivor does. A loop is
    /// sample-identical across the install as long as the edit leaves its
    /// per-sample order (and so its delayed edge) as it was. Last, each
    /// survivor takes the payloads the publication carries for it (see
    /// [`Handover`](super::Handover)), and the drain takes the room the publication carries
    /// for the tables' ramps.
    pub(super) fn install(&mut self, publication: &mut Publication) {
        self.flush_replaced(publication);
        let mut moved = 0;
        for (id, instance) in self.modules.iter_mut() {
            if let Some((idx, _, slot)) = publication.modules.get_full_mut(id.as_str()) {
                if publication.survivor[idx] {
                    std::mem::swap(slot, instance);
                    moved += 1;
                } else if slot.module_mut().take_over(instance.module_mut()) {
                    // Rebuilt in place, carrying on from what the running
                    // instance was playing: its feedback carry follows too.
                    publication.inherited[idx] = true;
                }
            }
        }
        let expected = publication.survivor_count();

        std::mem::swap(&mut self.modules, &mut publication.modules);
        self.keep_tails_retired(publication);
        std::mem::swap(&mut self.sinks, &mut publication.sinks);
        std::mem::swap(&mut self.edges, &mut publication.edges);
        publication.topology.swap_with(self);
        self.published = true;
        if let (Some(taps), Some(out)) = (publication.note_taps.as_mut(), self.note_out.as_mut()) {
            std::mem::swap(taps, &mut self.note_taps);
            self.note_taps.take_over(taps, out, self.current_sample);
        }
        if let (Some(keys), Some(taps)) = (publication.tap_keys.as_mut(), self.output_taps.as_mut())
        {
            taps.install(keys);
        }

        // A survivor missing from the running map (which the publisher's
        // mirror rules out) or buffers sized for another block size fall back
        // to recompiling from the instances themselves, so the hot path never
        // indexes a placeholder's missing ports. Recompiling resets every
        // carry, so the fallback copies none. It keeps the inputs, though:
        // the module order is already the installed one, so it resets only
        // ports whose connectivity it changes. Recompiling allocates on the
        // audio thread, so each fallback is counted in the backend's
        // `AudioDiagnostics` for status readers.
        if moved != expected || self.topology.block_capacity != self.block_size.clamp(1, MAX_BLOCK)
        {
            self.topo_dirty = true;
            if let Some(diagnostics) = &self.diagnostics {
                diagnostics.record_graph_rebuild();
            }
        } else {
            self.carry_survivors(publication);
            self.carry_inherited(publication);
        }
        self.reset_installed_inputs(publication, moved);
        self.hand_over(publication);
        // Before the tables are found again on the graph it installs.
        let room = publication.ramp_room.as_mut();
        if let (Some(room), Some(drain)) = (room, self.requests.as_mut()) {
            drain.watches.take_room(room);
        }
    }

    /// Whether the running module at `old` in the retired map and the
    /// installed module at `new` have the same id: the defensive check every
    /// use of a remap makes before trusting an entry.
    fn same_module(
        &self,
        retired: &IndexMap<String, ModuleInstance>,
        old: usize,
        new: usize,
    ) -> bool {
        match (retired.get_index(old), self.modules.get_index(new)) {
            (Some((old_id, _)), Some((new_id, _))) => old_id == new_id,
            _ => false,
        }
    }

    /// Brings every installed module's inputs in line with the installed
    /// connectivity (see [`Self::reset_module_inputs`]). Each survivor is
    /// compared with its connectivity in the retired topology, by the
    /// survivor remap, so its inputs that stay unconnected keep their
    /// values and an input it unpatches glides to rest from what the retired
    /// routes last carried; every other module starts fresh, and the
    /// releases in flight follow their modules. Defensive: unless the remap
    /// covers the retired map and vouches, id for id, for every one of the
    /// `moved` survivors, every module starts fresh. Allocation-free.
    fn reset_installed_inputs(&mut self, retired: &Publication, moved: usize) {
        let remap = &retired.remap;
        let vouched = remap.len() == retired.modules.len()
            && remap.survivors().count() == moved
            && remap
                .survivors()
                .all(|(old, new)| self.same_module(&retired.modules, old, new));
        if vouched {
            // A share's source follows its module by id, rebuilt or not. A
            // release or onset follows its module when it survives or takes
            // over the running instance, inputs and all.
            let (modules, retired_modules) = (&self.modules, &retired.modules);
            let now_at = |old: usize| moved_to(retired_modules, modules, old);
            let kept = |old: usize| {
                (remap.get(old)).or_else(|| {
                    now_at(old).filter(|&new| took_over(modules, retired, new) == Some(old))
                })
            };
            self.releases.remap(kept, now_at);
            // Their sources stay in the retired order until every input is
            // reset, so what each lost cable was heard at is found by it.
            self.onsets.remap_modules(kept);
            let fresh = Fresh::of(&retired.survivor, &retired.inherited);
            self.settle_falling(&retired.topology.out_prev, Some(&retired.modules), fresh);
        } else {
            self.releases.clear();
            self.onsets.clear();
        }
        for mi in 0..self.modules.len() {
            let survivor = retired.survivor.get(mi).copied().unwrap_or(false);
            let kept = survivor || took_over(&self.modules, retired, mi).is_some();
            if !(vouched && kept) {
                self.reset_module_inputs(mi, None);
            }
        }
        if vouched {
            let fresh = Fresh::of(&retired.survivor, &retired.inherited);
            let was = |old| Previous::of(&retired.topology, old, Some(&retired.modules), fresh);
            for (old, new) in remap.survivors() {
                self.reset_module_inputs(new, was(old));
            }
            // A module rebuilt taking over the running instance keeps its
            // inputs as a survivor does.
            for new in 0..self.modules.len() {
                if let Some(old) = took_over(&self.modules, retired, new) {
                    self.reset_module_inputs(new, was(old));
                }
            }
            let (modules, retired_modules) = (&self.modules, &retired.modules);
            self.onsets
                .remap_sources(|old| moved_to(retired_modules, modules, old));
        }
    }

    /// Copies the previous-block outputs of each instance a rebuilt module
    /// took over from (see [`Module::inherit`](crate::Module::inherit)) into the rebuilt module's
    /// carry, so a delayed edge out of it reads what was last played rather
    /// than silence. Pairs them by id; allocation- and free-free. An entry
    /// whose output port counts disagree is skipped (left at zero).
    fn carry_inherited(&mut self, retired: &Publication) {
        for (new, _) in retired.inherited.iter().enumerate().filter(|(_, &i)| i) {
            let old = self
                .modules
                .get_index(new)
                .and_then(|(id, _)| retired.modules.get_index_of(id.as_str()));
            let (Some(src), Some(dst)) = (
                old.and_then(|old| retired.topology.out_prev.get(old)),
                self.topology.out_prev.get_mut(new),
            ) else {
                continue;
            };
            if src.len() == dst.len() {
                dst.copy_from_slice(src);
            }
        }
    }

    /// Copies each survivor's previous-block outputs from the retired
    /// topology into the installed one, by the publication's survivor remap.
    /// Copies f32s between buffers both sides already own, so it never
    /// allocates or frees. Defensive: a remap that does not cover the
    /// retired map carries nothing, and an entry whose ids or output port
    /// counts disagree is skipped (left at zero) rather than trusted.
    fn carry_survivors(&mut self, retired: &Publication) {
        if retired.remap.len() != retired.modules.len() {
            return;
        }
        for (old, new) in retired.remap.survivors() {
            if !self.same_module(&retired.modules, old, new) {
                continue;
            }
            let (Some(src), Some(dst)) = (
                retired.topology.out_prev.get(old),
                self.topology.out_prev.get_mut(new),
            ) else {
                continue;
            };
            // Each carry holds one value per output port.
            if src.len() == dst.len() {
                dst.copy_from_slice(src);
            }
        }
    }
}

/// The index in `retired`'s map of the running instance that the module at
/// `new` in `modules` took over as it installed, carrying on with its
/// inputs (see `GraphChange::upsert_carried` and
/// `GraphChange::upsert_kept`): none for any other module.
fn took_over(
    modules: &IndexMap<String, ModuleInstance>,
    retired: &Publication,
    new: usize,
) -> Option<usize> {
    let carried =
        retired.carried.get(new) == Some(&true) || retired.keeps_notes.get(new) == Some(&true);
    let inherited = retired.inherited.get(new) == Some(&true);
    (carried && inherited)
        .then(|| moved_to(modules, &retired.modules, new))
        .flatten()
}
