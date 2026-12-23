//! Playing the cell: what each sample's inputs do, the step a clock edge
//! starts, and what the end of a cycle plays next.

use super::*;

impl CellSequencer {
    /// Publishes the cell playing (telemetry).
    pub(super) fn set_cell(&self, cell: usize) {
        self.cells.publish(CELL, RtValue::I32(cell as i32));
    }

    /// Sets and publishes the completed loops of the playing cell.
    pub(super) fn set_loop_count(&mut self, loops: u32) {
        self.loop_count = loops;
        let shown = loops.min(i32::MAX as u32) as i32;
        self.cells.publish(LOOP_COUNT, RtValue::I32(shown));
    }

    pub(super) fn get_step(&self, sequence_index: usize, step_index: usize) -> Step {
        self.sequences
            .get(sequence_index)
            .and_then(|sequence| sequence.get(step_index))
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn start_step(&mut self) {
        let step = self.get_step(self.current_sequence, self.current_step);
        // The look-ahead stays within the cell: no gate holds into a held
        // first step, and a decorated one plays its chain on the beat.
        let next_index = self.current_step + 1;
        let next = (next_index < self.step_count())
            .then(|| self.get_step(self.current_sequence, next_index));
        let gate_length = if !step.held {
            step.gate_length.unwrap_or(self.voice.gate_length)
        } else if next.as_ref().is_some_and(|next| next.note.is_some()) {
            // Release in time for the new note to retrigger.
            self.voice.gate_length
        } else {
            1.0
        };
        self.voice.start_step(StepCue {
            step,
            gate_length,
            bridges: next.as_ref().is_some_and(|next| next.held),
            next,
            // Only the note the voice holds counts here.
            gate_was_high: false,
        });
    }

    /// Ends one-shot playback: silence the voice and latch the `ended` gate.
    pub(super) fn finish(&mut self) {
        self.set_finished(true);
        self.voice.silence();
    }

    /// Updates `finished` and publishes it as the read-only `ended`
    /// control (an event-rate store, not per sample).
    pub(super) fn set_finished(&mut self, finished: bool) {
        self.finished = finished;
        self.cells.publish(ENDED, RtValue::Bool(finished));
    }

    /// Steps in a cycle: the playing cell's own when following its length,
    /// or the `step_count` control, also for an empty cell, so never 0.
    pub(super) fn step_count(&self) -> usize {
        if self.follow_cell_length {
            match self.sequences.get(self.current_sequence) {
                Some(cell) if !cell.is_empty() => return cell.len().min(MAX_STEPS),
                _ => {}
            }
        }
        self.step_count
    }

    pub(super) fn process_sample(&mut self, i: usize) {
        let clock = self.inputs.at(CLOCK_IN, i);
        let reset = self.inputs.at(RESET_IN, i);
        let next_cell = self.inputs.at(NEXT_CELL_IN, i);
        let previous_cell = self.inputs.at(PREVIOUS_CELL_IN, i);

        if let Some(cell) = self.selection_at(i) {
            let cell = normalize_sequence_index(cell, self.sequences.len());
            if cell != self.selected {
                self.request_sequence_change(i, cell);
            }
        }

        if rises(reset, self.last_reset_in) {
            self.current_step = 0;
            self.restart = true;
            self.voice.silence();
            self.set_finished(false);
        }

        let advances = std::mem::take(&mut self.next_requested)
            .saturating_add(u32::from(rises(next_cell, self.last_next_cell_in)));
        if advances > 0 {
            let target = self.advance_sequence_offset(advances as isize);
            self.request_sequence_change(i, target);
        }

        if rises(previous_cell, self.last_previous_cell_in) {
            let target = self.advance_sequence_offset(-1);
            self.request_sequence_change(i, target);
        }

        // Leaving one_shot mode while finished re-arms playback.
        if self.finished && !self.voice.one_shot {
            self.set_finished(false);
        }

        if rises(clock, self.last_gate_in) {
            // Edges a finished one-shot bank ignores still keep time, so
            // the first step after it plays at the clock's length.
            let advances = self.voice.clock_edge() && !self.restart;
            if !self.finished {
                self.restart = false;
                self.play_edge(advances);
            }
        }

        let sounding = self.voice.next_sample();
        self.outputs.set(
            i,
            [
                sounding.frequency,
                f32::from(sounding.gate),
                sounding.velocity,
                self.current_step as f32,
                self.current_sequence as f32,
                f32::from(self.finished),
            ],
        );

        self.last_gate_in = clock;
        self.last_reset_in = reset;
        self.last_next_cell_in = next_cell;
        self.last_previous_cell_in = previous_cell;
    }

    /// Plays the step a clock edge starts: the next one when it `advances`,
    /// or the current one.
    fn play_edge(&mut self, advances: bool) {
        if advances {
            self.advance_step();
        }
        if !self.finished {
            self.start_step();
        }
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
        } else if !self.voice.one_shot {
            self.set_loop_count(self.loop_count.saturating_add(1));
            self.current_step = 0;
        } else if self.current_sequence + 1 < self.sequences.len() {
            self.switch_to_cell(self.current_sequence + 1);
        } else {
            self.finish();
        }
    }
}
