//! Plain writes staged per control: a request's write takes its hold as it
//! falls due, and its setter runs at a flush ([`flush_staged`]), as its
//! module is about to process or before something needs it applied. The
//! heard result is the same; a ramp starting from the control reads the
//! staged value ([`ControlCells::current`]). Slots are allocated with the
//! module, and only the thread running it touches them (`Relaxed`).
//!
//! One write stands on a control at a sample ([`contest`]): of the requests
//! reaching it there, staged or applied at once, the one due last, then of
//! the higher rank, then received last, as if each had applied on time.
//! Behind an edit held to a later block, a write is weighed so against one
//! applied since the edit was first due too ([`Outcomes::edit_held`]).
//! One that loses reports so at once, and a staged one's setter never runs.
//! A write applied at once runs after the weaker writes staged on its
//! module and before the stronger ([`flush_staged_before`]).

use std::sync::atomic::Ordering::Relaxed;

use super::automation::take_automation;
use super::cells::{apply_declared, encode, ControlCells};
use super::declare::{ControlDecl, ControlTable};
use super::hold::{admits_hold, Rank, Standing};
use super::outcome::{Outcome, Outcomes};
use super::request::{ControlIndex, RtValue};
use crate::Module;

mod slots;
mod staging;

pub(crate) use slots::Staged;
pub(crate) use staging::{Applying, Staging};

use slots::{Slot, EMPTY};

/// Where a write applied at once runs among the writes staged on its
/// module at its sample ([`flush_staged_before`]): after those weaker than
/// `key` (by due sample, rank and receipt), before the stronger.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Before {
    at: u64,
    key: (u64, Rank, u64),
    event: bool,
}

impl Before {
    /// For a write of `standing`, weighed as [`contest`] weighs it.
    pub(crate) fn write(standing: Standing, applying: Applying) -> Self {
        let key = (standing.due, standing.rank, applying.id.0);
        let (at, event) = (applying.at, false);
        Self { at, key, event }
    }

    /// For an event, which holds nothing: after every write staged at its
    /// sample due no later than it, before those due after it, so it reads
    /// the values in force at its own due sample: one a write due after it
    /// replaced there runs before it (`Slot::earlier`).
    pub(crate) fn event(applying: Applying) -> Self {
        let key = (applying.due, Rank::MAX, u64::MAX);
        let (at, event) = (applying.at, true);
        Self { at, key, event }
    }

    /// The sample it applies at.
    pub(crate) fn at(self) -> u64 {
        self.at
    }
}

/// Weighs a write of `standing`, applying as `applying` names, against the
/// write standing on `control` at the same sample (see the module docs),
/// then against the holds as [`admits_hold`] does: `Err` what it loses
/// as. Once it wins, a write staged there gives way: `Ok(true)` when one
/// did. Allocation- and lock-free.
pub(crate) fn contest<M: Module + ?Sized>(
    module: &M,
    control: ControlIndex,
    standing: Standing,
    applying: Applying,
    outcomes: &mut Outcomes,
) -> Result<bool, Outcome> {
    let Some(slot) = module
        .declared()
        .and_then(|(_, cells)| cells.staged.slots.get(usize::from(control.0)))
    else {
        return Ok(false);
    };
    let mine = (standing.due, standing.rank, applying.id.0);
    let since = outcomes
        .staging
        .since
        .unwrap_or(applying.at)
        .min(applying.at);
    if let Some(theirs) = slot
        .standing(|at| at >= since)
        .filter(|theirs| mine < *theirs)
    {
        return Err(standing.rank.loses_to(theirs.1));
    }
    admits_hold(module, control, standing)?;
    Ok(slot.give_way(applying.at, (standing.due, standing.rank), outcomes))
}

/// Records that a write of `standing`, applying as `applying` names,
/// applied at once to `control` and every control it reaches: it stands
/// there for [`contest`], but for a stronger write still staged there to
/// run after it. Allocation- and lock-free.
pub(crate) fn stand<M: Module + ?Sized>(
    module: &M,
    control: ControlIndex,
    standing: Standing,
    applying: Applying,
) {
    let mut stand = |_: &ControlTable, cells: &ControlCells, index: ControlIndex| {
        let slot = cells.staged.slots.get(usize::from(index.0));
        if let Some(slot) = slot.filter(|slot| slot.held.load(Relaxed) == EMPTY) {
            slot.stand(standing, applying);
        }
    };
    if let Some((table, cells)) = module.declared() {
        stand(table, cells, control);
    }
    module.for_each_alias(control, &mut stand);
}

/// Declared `control` of `module`, its cells, and the slot it stages in.
#[inline]
fn slot_of<M: Module + ?Sized>(
    module: &M,
    control: ControlIndex,
) -> Option<(&ControlDecl, &ControlCells, &Slot)> {
    let (table, cells) = module.declared()?;
    let slot = cells.staged.slots.get(usize::from(control.0))?;
    Some((table.decl(control)?.0, cells, slot))
}

/// Stages a plain write, taking its hold now: `Ok(false)` when it must apply
/// at once (an event, or a control that rewrites others), `Err` what it
/// lost as ([`contest`]). One staged at an earlier sample flushes first.
/// Allocation- and lock-free.
pub(crate) fn stage_write<M: Module + ?Sized>(
    module: &mut M,
    control: ControlIndex,
    value: RtValue,
    standing: Standing,
    applying: Applying,
    outcomes: &mut Outcomes,
) -> Result<bool, Outcome> {
    let Some((decl, _, slot)) = slot_of(module, control) else {
        return Ok(false);
    };
    let earlier = slot.held.load(Relaxed) != EMPTY && slot.at.load(Relaxed) != applying.at;
    let mut rewrites = false;
    module.for_each_alias(control, &mut |_, _, _| rewrites = true);
    if rewrites || decl.event {
        return Ok(false);
    }
    if earlier {
        flush_staged(module, outcomes);
    }
    let listed = contest(&*module, control, standing, applying, outcomes).inspect_err(|_| {
        if let Some((_, _, slot)) = slot_of(module, control) {
            slot.keep_earlier(standing, value);
        }
    })?;
    // Automation still waiting was written before this sample.
    take_automation(module);
    let Some((decl, cells, slot)) = slot_of(module, control) else {
        return Ok(false);
    };
    let prev = cells.holds.swap(control, standing);
    // In the place of one that gave way, as if neither had applied.
    let prev = if listed {
        slot.prev.load(Relaxed)
    } else {
        // Only a write given way at this sample is read in its place.
        slot.earlier.store(EMPTY, Relaxed);
        prev
    };
    slot.value.store(encode(value), Relaxed);
    slot.held.store(encode(decl.held(value)), Relaxed);
    slot.stand(standing, applying);
    slot.timed.store(applying.timed, Relaxed);
    slot.prev.store(prev, Relaxed);
    // One that gave way here keeps its place in the order.
    if !listed {
        cells.staged.push(control);
    }
    outcomes.park();
    Ok(true)
}

/// Runs every setter staged on `module`, in order, and reports each; one
/// refused gives back its hold, and stands no more. Allocation- and
/// lock-free.
#[inline]
pub(crate) fn flush_staged<M: Module + ?Sized>(module: &mut M, outcomes: &mut Outcomes) {
    flush_staged_before(module, None, outcomes);
}

/// [`flush_staged`], once a condition waits on a write staged on `module`
/// (one staged before the condition started): it learns the write applied
/// at its sample, as a write it waits on applies at once. Allocation- and
/// lock-free.
pub(crate) fn flush_watched<M: Module + ?Sized>(module: &mut M, outcomes: &mut Outcomes) {
    let watched = match module.declared() {
        Some((_, cells)) => cells.staged.watched(&outcomes.chains),
        None => false,
    };
    if watched {
        flush_staged(module, outcomes);
    }
}

/// [`flush_staged`], but a write staged at `than`'s sample that runs after
/// it ([`Before`]) stays staged. Allocation- and lock-free.
pub(crate) fn flush_staged_before<M: Module + ?Sized>(
    module: &mut M,
    than: Option<Before>,
    outcomes: &mut Outcomes,
) {
    if outcomes.staged() == 0 {
        return;
    }
    let len = match module.declared() {
        Some((_, cells)) if !cells.staged.is_empty() => cells.staged.len.load(Relaxed),
        _ => return,
    };
    let mut kept = 0;
    for position in 0..len {
        let Some((_, cells)) = module.declared() else {
            return;
        };
        if cells.staged.keeps(position, kept, than) {
            let earlier = than.filter(|than| than.event);
            let earlier = earlier.and_then(|than| cells.staged.earlier_by(kept, than.key.0));
            if let Some((control, value)) = earlier {
                // Reported already, as it gave way; only its value is read.
                let _ = apply_declared(module, control, value);
            }
            kept += 1;
            continue;
        }
        let Some(write) = cells.staged.take(position) else {
            continue;
        };
        let outcome = match apply_declared(module, write.control, write.value) {
            Ok(()) => write.outcome,
            Err(refusal) => {
                if let Some((_, cells)) = module.declared() {
                    cells.holds.restore(write.control, write.hold, write.prev);
                    if let Some(slot) = cells.staged.slots.get(usize::from(write.control.0)) {
                        slot.hold.store(0, Relaxed);
                    }
                }
                Outcome::Refused(refusal)
            }
        };
        outcomes.flushed(write.id, outcome, write.timed);
    }
    if let Some((_, cells)) = module.declared() {
        cells.staged.len.store(kept, Relaxed);
    }
}

#[cfg(test)]
mod tests;
