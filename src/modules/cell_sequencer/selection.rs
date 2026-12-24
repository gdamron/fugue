//! Which cell a selection asks for, and switching to it at once or at the
//! cycle's end.

use super::*;

impl CellSequencer {
    /// The cell a selection asks for at sample `i`, if one does: the
    /// `select_cell` input while connected, which owns the selection, or
    /// else a request applied since the last sample.
    pub(super) fn selection_at(&mut self, i: usize) -> Option<usize> {
        let requested = self.requested.take();
        if self.inputs.connected(SELECT_CELL_IN) {
            Some(self.inputs.at(SELECT_CELL_IN, i).max(0.0).round() as usize)
        } else {
            requested
        }
    }

    fn effective_wait_for_cycle_end(&self, i: usize) -> bool {
        if self.inputs.connected(WAIT_FOR_CYCLE_END_IN) {
            self.inputs.at(WAIT_FOR_CYCLE_END_IN, i) > 0.5
        } else {
            self.wait_for_cycle_end
        }
    }

    /// Plays `cell` from its first step.
    pub(super) fn switch_to_cell(&mut self, cell: usize) {
        self.current_cell = cell;
        self.selected = cell;
        self.current_step = 0;
        self.voice.forget_note();
        self.set_cell(cell);
        self.set_loop_count(0);
    }

    /// Selects `cell` of the bank: plays it from the next clock edge, or once
    /// the cycle ends. Kept out of line: it is rare, and its three copies in
    /// the per-sample path would slow every sample.
    #[inline(never)]
    pub(super) fn request_cell(&mut self, i: usize, cell: usize) {
        if self.bank.is_empty() {
            self.current_step = 0;
            return;
        }
        self.selected = cell;
        if self.effective_wait_for_cycle_end(i) && !self.transport.finished() {
            self.pending_cell = Some(cell);
        } else {
            self.pending_cell = None;
            self.switch_to_cell(cell);
            self.transport.restart(&mut self.voice);
        }
    }

    /// The cell `offset` from the one selected, wrapping around the bank.
    pub(super) fn cell_at_offset(&self, offset: isize) -> usize {
        let len = self.bank.len().max(1) as isize;
        (self.selected as isize + offset).rem_euclid(len) as usize
    }
}
