//! Ranges a reload changes on modules that play on: each takes hold as the
//! publication installs, and a value now outside its range is brought to
//! the nearest end by a write there, gliding as any write does.

use super::Publication;
use crate::control_request::{apply_declared, holds_state, Automation, ControlIndex, RtValue};
use crate::invention::graph::SignalGraph;
use crate::Module;

/// The range control `control` of the module at `module_idx` of a
/// publication is narrowed to from its install on; `None` lifts it. Its
/// surface has made room for it.
pub(crate) struct Renarrowed {
    pub(crate) module_idx: usize,
    pub(crate) control: ControlIndex,
    pub(crate) range: Option<(f32, f32)>,
    /// The control and those it reaches, to read where each stands.
    pub(crate) reached: Option<Automation>,
}

impl Publication {
    /// Holds what applies from here on within the ranges it changes: a
    /// timed edit's, as it is taken, so the writes landing with it are held
    /// by its ranges, not by those they replace. What each control holds is
    /// brought within as it installs. Allocation-, free- and lock-free.
    pub(super) fn hold_landing_writes(&self) {
        for change in &self.ranges {
            if let Some(reached) = &change.reached {
                reached.cells.renarrow(change.control, change.range);
            }
        }
    }
}

impl SignalGraph {
    /// Narrows each control `publication` lists. A write made earlier and
    /// still staged is held as it applies. A rebuilt module was built
    /// within its range, but one that took over what the instance it
    /// replaced was playing writes its value there again. Allocation-,
    /// free- and lock-free.
    pub(super) fn renarrow(&mut self, publication: &Publication) {
        for change in &publication.ranges {
            let arrival = publication.arrivals.get(change.module_idx);
            let Some((_, instance)) = self.modules.get_index_mut(change.module_idx) else {
                continue;
            };
            let took_over = arrival.is_some_and(|arrival| arrival.inherited());
            narrow(instance.module_mut(), change, took_over);
        }
    }
}

/// Narrows one control of `module`, and writes what it holds again when
/// that is now outside, or when a control it reaches is or may be, as one
/// of a module that `took_over` may.
fn narrow(module: &mut dyn Module, change: &Renarrowed, took_over: bool) {
    let control = change.control;
    crate::control_request::take_automation(module);
    // A development reads its first alias: a schedule writes past it.
    let aliased = module.alias_value(control);
    let Some((table, cells)) = module.declared() else {
        return;
    };
    cells.renarrow(control, change.range);
    let mut again = took_over;
    if let (Some(range), Some(reached)) = (change.range, &change.reached) {
        again |= reached.outside(range).is_some();
    }
    let Some(value @ RtValue::F32(_)) = aliased.or_else(|| cells.load(control)) else {
        return;
    };
    let held = cells.hold_narrowed(control, value);
    if holds_state(table, control) && (held != value || again) {
        let _ = apply_declared(module, control, held);
    }
}
