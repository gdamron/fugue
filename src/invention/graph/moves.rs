//! Moving the settings of a piece's own control (see
//! [`piece_controls`](crate::invention::piece_controls)): all of them, at
//! the sample the write to it applies.

use super::SignalGraph;
use crate::control_request::{
    apply_declared, flush_staged_before, take_automation, Before, ControlIndex, Outcomes, Refusal,
};
use crate::invention::piece_controls::Moved;

impl SignalGraph {
    /// Where control `control` of the module at `module_idx` puts the
    /// setting at `position` of those it moves: none for any control but a
    /// piece's own.
    fn moved(&self, module_idx: usize, control: ControlIndex, position: usize) -> Option<Moved> {
        let (_, instance) = self.modules.get_index(module_idx)?;
        (instance.module().piece_controls()?).moved(control, position)
    }

    /// Moves every setting of `control`, just written on the module at
    /// `module_idx`, to where it now puts it, each as a write to the
    /// setting itself applies: within its range, gliding if it does. One
    /// refusing leaves the control and the other settings where the write
    /// put them, though the request then reads refused, for the refusal it
    /// returns. Allocation-, free- and lock-free.
    pub(super) fn move_settings(
        &mut self,
        module_idx: usize,
        control: ControlIndex,
    ) -> Result<(), Refusal> {
        let mut moved = Ok(());
        let mut position = 0;
        while let Some(to) = self.moved(module_idx, control, position) {
            position += 1;
            let applied = match self.modules.get_index_mut(to.module) {
                Some((_, instance)) => {
                    // Automation still waiting was written before this sample.
                    take_automation(instance.module_mut());
                    apply_declared(instance.module_mut(), to.control, to.value)
                }
                None => Err(Refusal::TargetGone),
            };
            moved = moved.and(applied);
        }
        moved
    }

    /// Flushes what is staged on each module `control` moves a setting of,
    /// but for the writes that run after `than`, as is done for the module
    /// a write is to (see [`flush_staged_before`]).
    pub(super) fn flush_settings(
        &mut self,
        (module_idx, control): (usize, ControlIndex),
        than: Option<Before>,
        outcomes: &mut Outcomes,
    ) {
        let mut position = 0;
        while let Some(to) = self.moved(module_idx, control, position) {
            position += 1;
            if let Some((_, instance)) = self.modules.get_index_mut(to.module) {
                flush_staged_before(instance.module_mut(), than, outcomes);
            }
        }
    }

    /// Whether the module at `module_idx` is where a piece's own controls
    /// are.
    pub(super) fn moves_settings(&self, module_idx: usize) -> bool {
        let module = self.modules.get_index(module_idx);
        module.is_some_and(|(_, instance)| instance.module().piece_controls().is_some())
    }
}
