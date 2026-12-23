//! Which cell plays: selections, at once or at the cycle's end, and what the
//! end of a cycle plays next.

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

    fn apply_sequence_change(&mut self, sequence_index: usize) {
        let sequence_index = normalize_sequence_index(sequence_index, self.sequences.len());
        // An explicit cell selection re-arms a finished one-shot sequencer.
        self.set_finished(false);
        self.pending_sequence = None;
        self.switch_to_cell(sequence_index);
        self.voice.silence();
        // The new cell's first pitch shows before a clock edge plays it.
        let first = self.get_step(sequence_index, 0);
        self.voice.set_note(first.note);
    }

    /// Plays `cell` from its first step.
    fn switch_to_cell(&mut self, cell: usize) {
        self.current_sequence = cell;
        self.selected = cell;
        self.current_step = 0;
        self.voice.set_note(None);
        self.set_cell(cell);
        self.set_loop_count(0);
    }

    pub(super) fn request_sequence_change(&mut self, i: usize, sequence_index: usize) {
        if self.sequences.is_empty() {
            self.current_step = 0;
            return;
        }

        let sequence_index = normalize_sequence_index(sequence_index, self.sequences.len());
        self.selected = sequence_index;

        if self.effective_wait_for_cycle_end(i) && !self.finished {
            self.pending_sequence = Some(sequence_index);
        } else {
            self.apply_sequence_change(sequence_index);
        }
    }

    pub(super) fn advance_sequence_offset(&self, offset: isize) -> usize {
        if self.sequences.is_empty() {
            return 0;
        }

        let len = self.sequences.len() as isize;
        let base = self.selected as isize;
        (base + offset).rem_euclid(len) as usize
    }

    /// Moves to the step a clock edge starts. At the cycle's end that is the
    /// first step of a cell waiting for it, of the next cell in one-shot
    /// playback (which finishes after the last), or of the same cell again.
    pub(super) fn advance_step(&mut self) {
        let next_step = self.current_step + 1;
        if next_step < self.step_count() {
            self.current_step = next_step;
        } else if let Some(cell) = self.pending_sequence.take() {
            self.switch_to_cell(cell);
        } else if !self.one_shot {
            self.set_loop_count(self.loop_count.saturating_add(1));
            self.current_step = 0;
        } else if self.current_sequence + 1 < self.sequences.len() {
            self.switch_to_cell(self.current_sequence + 1);
        } else {
            self.finish();
        }
    }
}
