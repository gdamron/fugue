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
        for (index, exposed) in (self.exposed.iter().take(previous.exposed.len())).enumerate() {
            let control = ControlIndex(index as u16);
            if !holds_state(&self.table, control) {
                continue;
            }
            let Some(value) = previous.cells.load(control) else {
                continue;
            };
            // The piece may narrow this instance as it did not the last.
            let value = self.cells.hold_narrowed(control, value);
            self.cells.publish(control, value);
            let value = held(value, exposed.range);
            for alias in exposed.aliases.iter().filter(|a| a.module >= first) {
                let Some(module) = modules.get_mut(alias.module) else {
                    continue;
                };
                if let Some(value) = alias.converted(value) {
                    let _ = apply_declared(module.module_mut(), alias.index, value);
                }
            }
        }
    }
}
