//! What a development instance rebuilt at another voice count takes over
//! of the values the instance it replaces holds (see `super::super::carry`).

use super::*;
use crate::control_request::holds_state;

impl DevelopmentControls {
    /// Copies each value `previous` holds into its own cells, and applies
    /// it to each declared alias in a module from `first` on: the voices a
    /// count change added, built from the config rather than played. Takes
    /// its holds too, so a control held against automation stays held. An
    /// event fires nothing and a payload is left as built. Audio thread:
    /// allocation-, free- and lock-free as long as the inner modules'
    /// `apply` are.
    pub(in crate::invention::development) fn seed_from(
        &self,
        previous: &DevelopmentControls,
        modules: &mut [GraphModule],
        first: usize,
    ) {
        self.cells.holds.copy_from(&previous.cells.holds);
        for index in 0..self.aliases.len().min(previous.aliases.len()) {
            let control = ControlIndex(index as u16);
            if !holds_state(&self.table, control) {
                continue;
            }
            let Some(value) = previous.cells.load(control) else {
                continue;
            };
            self.cells.publish(control, value);
            let value = match (self.ranges[index], value) {
                (Some((min, max)), RtValue::F32(number)) => RtValue::F32(number.max(min).min(max)),
                _ => value,
            };
            for alias in self.aliases[index].iter().filter(|a| a.module >= first) {
                let Some(module) = modules.get_mut(alias.module) else {
                    continue;
                };
                let kind = alias.kind;
                let converted = kind.and_then(|kind| {
                    convert(alias.handed(value), kind, alias.clamp, &alias.choices)
                });
                if let Some(value) = converted {
                    let _ = apply_declared(module.module_mut(), alias.index, value);
                }
            }
        }
    }

    /// Calls `f` with each inner control `control` reaches on the first
    /// of `voices` (inner modules, every voice of the pool), and the value
    /// `value` hands it, when the key reaches every one of them alike: a
    /// key for the whole pool, which a voice that left it still hears. A
    /// key reaching only some voices, or one that fires an event, calls
    /// nothing. Audio thread:
    /// allocation-, free- and lock-free.
    pub(in crate::invention::development) fn for_each_voice_alias(
        &self,
        control: ControlIndex,
        value: RtValue,
        voices: std::ops::Range<usize>,
        mut f: impl FnMut(ControlIndex, RtValue),
    ) {
        // An event (a note struck, a trigger) is the pool's own: only the
        // voices still in it take one.
        if self.table.decl(control).is_none_or(|(decl, _)| decl.event) {
            return;
        }
        let index = usize::from(control.0);
        let Some(aliases) = self.aliases.get(index) else {
            return;
        };
        let first = voices.start;
        let on = |v: usize| aliases.iter().filter(move |alias| alias.module == v);
        if voices.clone().any(|v| on(v).count() != on(first).count()) || on(first).count() == 0 {
            return;
        }
        let value = match (self.ranges.get(index).copied().flatten(), value) {
            (Some((min, max)), RtValue::F32(number)) => RtValue::F32(number.max(min).min(max)),
            _ => value,
        };
        for alias in on(first) {
            let kind = alias.kind;
            let converted = kind
                .and_then(|kind| convert(alias.handed(value), kind, alias.clamp, &alias.choices));
            if let Some(value) = converted {
                f(alias.index, value);
            }
        }
    }
}
