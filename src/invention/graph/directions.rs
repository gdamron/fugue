//! Carrying out a piece's directions (see [`crate::invention::directions`]):
//! the one just fired changes every setting its changes name, at the sample
//! its write applies.
//!
//! Each change is a user's write made at that sample: it loses to a
//! higher-ranked one there, holds its setting against automation from then
//! on, and ends whatever ramp ran on it.

use super::SignalGraph;
use crate::control_request::{
    admits_hold, apply_declared, take_automation, take_hold, ControlIndex, ControlTarget, Ramps,
    RtValue, Standing,
};
use crate::invention::directions::changes::{Goal, Number};
use crate::invention::piece_controls::{Change, PieceControls};
use crate::invention::shown_controls::moves::PIECE;

impl SignalGraph {
    /// Settles a write just applied to `target` with `ramps`: it ends those
    /// on what it reaches, and a direction it fired makes its changes.
    /// Allocation-, free- and lock-free.
    pub(super) fn settle_written(&mut self, target: &ControlTarget, ramps: &mut Ramps) {
        ramps.supersede(target, &*self);
        if self.fired(target) {
            self.fire(target, Some(ramps));
        }
    }

    /// [`Self::settle_written`] for a write made with no request, to
    /// `control` of the module at `module_idx`, with the drain's ramps.
    pub(super) fn settle_direct(&mut self, module_idx: usize, control: ControlIndex) {
        let target = |generation| ControlTarget {
            generation,
            module_idx,
            control,
        };
        let settled = self.with_drain(|graph, drain| {
            let target = target(drain.installed);
            graph.settle_written(&target, &mut drain.watches.ramps);
        });
        if settled.is_none() && self.fired(&target(0)) {
            self.fire(&target(0), None);
        }
    }

    /// The module at `module_idx`, when it has the piece's own controls.
    fn piece_at(&self, module_idx: usize) -> Option<&PieceControls> {
        let (_, instance) = self.modules.get_index(module_idx)?;
        instance.module().piece_controls()
    }

    /// Whether the write just applied to `target` fired a direction.
    fn fired(&self, target: &ControlTarget) -> bool {
        (self.piece_at(target.module_idx)).is_some_and(|own| own.take_fired(target.control))
    }

    /// Makes each change of the direction `fired`.
    fn fire(&mut self, fired: &ControlTarget, mut ramps: Option<&mut Ramps>) {
        let change = |graph: &Self, position| {
            let own = graph.piece_at(fired.module_idx)?;
            own.change(fired.control, position)
        };
        let mut position = 0;
        while let Some(change) = change(self, position) {
            position += 1;
            self.make(&change, &change.target(fired), ramps.as_deref_mut());
        }
    }

    /// What `target` holds, when that is a number (never an event).
    fn number(&self, target: &ControlTarget) -> Option<Number> {
        let (_, instance) = self.modules.get_index(target.module_idx)?;
        let (table, cells) = instance.module().declared()?;
        let (decl, _) = table.decl(target.control)?;
        Number::of(decl, cells.narrowed(target.control)).filter(|_| !decl.event)
    }

    /// Makes `change` to `target`.
    fn make(&mut self, change: &Change, target: &ControlTarget, ramps: Option<&mut Ramps>) {
        let standing = Standing::user(self.current_sample);
        let Some((_, instance)) = self.modules.get_index_mut(target.module_idx) else {
            return;
        };
        let declared = instance.module().declared();
        let event = declared
            .and_then(|(table, _)| table.decl(target.control))
            .is_some_and(|(decl, _)| decl.event);
        if !event && admits_hold(instance.module(), target.control, standing).is_err() {
            return;
        }
        // Automation still waiting was written before this sample.
        take_automation(instance.module_mut());
        let Some(to) = self.arrives(change, target) else {
            return;
        };
        if let Some(ramps) = ramps {
            ramps.supersede(target, &*self);
        }
        self.put(target.module_idx, target.control, to);
        let _ = self.move_settings(target.module_idx, target.control);
        if let (false, Some((_, instance))) = (event, self.modules.get_index(target.module_idx)) {
            take_hold(instance.module(), target.control, standing);
        }
    }

    /// Where `change` takes `target`.
    fn arrives(&mut self, change: &Change, target: &ControlTarget) -> Option<RtValue> {
        let picked = match change.goal {
            Goal::To(value) => return Some(value),
            Goal::By(by) => self.stands(target)? + by,
            Goal::Between(min, max) => {
                let drawn = self.draw();
                min + (max - min) * drawn
            }
        };
        let number = self.number(target)?;
        let held = picked.max(number.min).min(number.max);
        let held = if number.whole { held.round() } else { held };
        Some(match self.integer(target) {
            true => RtValue::I32(held as i32),
            false => RtValue::F32(held),
        })
    }

    /// The next random number of the piece's.
    fn draw(&mut self) -> f32 {
        let own = self.modules.get_mut(PIECE);
        let own = own.and_then(|instance| instance.module_mut().piece_controls_mut());
        own.map_or(0.0, PieceControls::draw)
    }

    /// Whether `target` holds integers.
    fn integer(&self, target: &ControlTarget) -> bool {
        matches!(self.holds(target), Some(RtValue::I32(_)))
    }

    /// The value `target` holds: a development's, where its first inner
    /// control stands.
    fn holds(&self, target: &ControlTarget) -> Option<RtValue> {
        let (_, instance) = self.modules.get_index(target.module_idx)?;
        let module = instance.module();
        let reached = module.alias_value(target.control);
        reached.or_else(|| module.declared()?.1.current(target.control))
    }

    /// The number `target` stands at.
    fn stands(&self, target: &ControlTarget) -> Option<f32> {
        match self.holds(target)? {
            RtValue::F32(value) => Some(value).filter(|value| value.is_finite()),
            RtValue::I32(value) => Some(value as f32),
            _ => None,
        }
    }

    /// Writes `value` to `control` of the module at `module_idx`, holding
    /// nothing; false when it refuses.
    fn put(&mut self, module_idx: usize, control: ControlIndex, value: RtValue) -> bool {
        let Some((_, instance)) = self.modules.get_index_mut(module_idx) else {
            return false;
        };
        take_automation(instance.module_mut());
        apply_declared(instance.module_mut(), control, value).is_ok()
    }
}
