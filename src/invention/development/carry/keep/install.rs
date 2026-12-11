//! The audio thread's half of keeping an instance's inner modules (see
//! the parent module): taking them over as the instance installs.

use std::sync::atomic::Ordering;

use super::super::super::DevelopmentModule;
use super::super::{development, development_mut, voice, DIVISI};
use crate::control_request::{apply_declared, holds_state, ControlIndex};
use crate::modules::divisi::Divisi;
use crate::{Module, MAX_BLOCK};

impl DevelopmentModule {
    /// The audio thread's half (see the module docs): takes over the inner
    /// modules the change left as they were from `previous` when it is the
    /// instance the change was planned against. Allocates, frees and locks
    /// nothing.
    pub(in crate::invention::development) fn keep_inner_from(
        &mut self,
        previous: &mut dyn Module,
    ) -> bool {
        let Some(previous) = development_mut(previous) else {
            return false;
        };
        let Some(keep) = &self.carry.keep else {
            return false;
        };
        if keep.from != previous.carry.token
            || self.input_buffers.len() != previous.input_buffers.len()
            || self.output_buffers.len() != previous.output_buffers.len()
        {
            return false;
        }
        // A resting instance's modules have not moved on through its rest:
        // they catch up first, as for a write to it.
        if previous.rest.resting {
            previous.catch_up(MAX_BLOCK);
        }
        let (graph, old) = (&mut self.graph, &mut previous.graph);
        for &(at, from) in keep.moves.iter() {
            std::mem::swap(&mut graph.modules[at], &mut old.modules[from]);
            std::mem::swap(&mut graph.out_bufs[at], &mut old.out_bufs[from]);
            std::mem::swap(&mut graph.out_prev[at], &mut old.out_prev[from]);
            let built = old.modules[from].module();
            follow_document(graph.modules[at].module_mut(), built);
        }
        let mut took = false;
        for &(at, from) in keep.takes.iter() {
            let previous = old.modules[from].module_mut();
            if !graph.modules[at].module_mut().take_over(previous) {
                continue;
            }
            took = true;
            if graph.out_prev[at].len() == old.out_prev[from].len() {
                graph.out_prev[at].copy_from_slice(&old.out_prev[from]);
            }
            // It takes its sources for replaced (a mixer departs each
            // channel it heard): those still wired play on, as the outer
            // graph's install connects them again.
            let module = graph.modules[at].module_mut();
            for route in &graph.routes[at] {
                module.set_input_connected(route.to_port, true);
            }
        }
        // Nothing carried on: the instance starts fresh, its inputs too, as
        // any rebuild does.
        if keep.moves.is_empty() && !took {
            return false;
        }
        // A `divisi` the change touched (its `reuse_pitch`) gives the next
        // notes out as the one it replaces would have, and ends the notes
        // that one gave.
        if keep.takes.iter().any(|&(at, _)| at == DIVISI) {
            let old_divisi = old.modules[DIVISI].module().as_any();
            let new_divisi = graph.modules[DIVISI].module_mut().as_any_mut();
            if let (Some(new), Some(old)) = (
                new_divisi.and_then(|a| a.downcast_mut::<Divisi>()),
                old_divisi.and_then(|a| a.downcast_ref::<Divisi>()),
            ) {
                new.carry_voices_from(old);
            }
        }
        let fades = keep.fades;
        let moved = (keep.moves.iter()).find_map(|&(at, from)| (at == voice(0)).then_some(from));
        if let Some(count) = self.carry.voiced.as_ref().map(|voiced| voiced.count) {
            match fades {
                true => self.fade_leaving(previous, count),
                false => self.take_leaving(previous, count, count),
            }
        }
        // The voices that ring on follow the document as the kept voices
        // do: they take the values of a voice built from it.
        if let Some(leaving) = self.carry.leaving.as_mut().filter(|_| !fades) {
            let built = match moved {
                Some(from) => previous.graph.modules[from].module(),
                None => self.graph.modules[voice(0)].module(),
            };
            for held in leaving.held_voices() {
                follow_document(held.module_mut(), built);
            }
        }
        self.graph.current_sample = previous.graph.current_sample;
        self.output_buffers
            .copy_from_slice(&previous.output_buffers);
        // A value written to an input that stays unpatched holds across, a
        // held gate included (the install keeps it, as for a survivor).
        self.input_buffers.copy_from_slice(&previous.input_buffers);
        true
    }

    /// The instance is installed, whether it kept anything or not: its
    /// surface reads the values its modules hold from now on. Audio thread.
    pub(in crate::invention::development) fn installed(&self) {
        if let Some(keep) = &self.carry.keep {
            keep.waiting.store(false, Ordering::Release);
        }
    }
}

/// Gives `kept`, an inner module taken over, the values `built`, the module
/// of the same type and config built in its place, holds: those of the
/// document. A value written to it since is replaced, gliding as any write
/// to it does, and its holds are cleared. An event fires nothing, and a
/// payload is left as it plays (see `payload_differs`). A development
/// built alike follows leaf by leaf, so a name of it reaching several
/// controls leaves each at its own value in the document; it wakes first
/// if it rests and a value differs, as for a write. Audio thread:
/// allocation-, free- and lock-free as long as the modules' `apply` are.
pub(super) fn follow_document(kept: &mut dyn Module, built: &dyn Module) {
    let alike = |kept: &DevelopmentModule, built: &DevelopmentModule| {
        kept.graph.modules.len() == built.graph.modules.len()
    };
    if let (Some(fresh), Some(_)) = (development(built), development(kept)) {
        let differs = differs(kept, built);
        if let Some(inner) = development_mut(kept).filter(|inner| alike(inner, fresh)) {
            if differs {
                inner.wake_for_write();
            }
            let pairs = inner.graph.modules.iter_mut().zip(&fresh.graph.modules);
            for (mine, theirs) in pairs {
                follow_document(mine.module_mut(), theirs.module());
            }
            if let (Some((table, cells)), Some((_, theirs))) = (kept.declared(), built.declared()) {
                cells.take_states_from(theirs, table);
                cells.holds.copy_from(&theirs.holds);
            }
            return;
        }
    }
    let Some((_, theirs)) = built.declared() else {
        return;
    };
    for index in 0..theirs.len() {
        let control = ControlIndex(index as u16);
        let Some(value) = theirs.load(control) else {
            continue;
        };
        let differs = kept.declared().is_some_and(|(table, cells)| {
            holds_state(table, control) && cells.load(control) != Some(value)
        });
        if differs {
            let _ = apply_declared(kept, control, value);
        }
    }
    if let Some((_, cells)) = kept.declared() {
        cells.holds.copy_from(&theirs.holds);
    }
}

/// Whether a value `kept` holds, down through the developments inside it
/// built alike, is not the one `built` holds.
fn differs(kept: &dyn Module, built: &dyn Module) -> bool {
    if let (Some(kept), Some(built)) = (development(kept), development(built)) {
        if kept.graph.modules.len() == built.graph.modules.len() {
            let pairs = kept.graph.modules.iter().zip(&built.graph.modules);
            return pairs
                .into_iter()
                .any(|(k, b)| differs(k.module(), b.module()));
        }
    }
    let (Some((table, mine)), Some((_, theirs))) = (kept.declared(), built.declared()) else {
        return false;
    };
    (0..theirs.len()).any(|index| {
        let control = ControlIndex(index as u16);
        holds_state(table, control) && mine.load(control) != theirs.load(control)
    })
}
