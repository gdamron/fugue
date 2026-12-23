//! How the cell sequencer applies its declared controls and its bank, on
//! the thread that runs it: allocation-, free- and lock-free.

use super::*;

impl CellSequencer {
    pub(super) fn apply_control(
        &mut self,
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        Ok(match (control, value) {
            (STEP_COUNT, RtValue::I32(count)) => {
                self.step_count = count.clamp(1, MAX_STEPS as i32) as usize;
                RtValue::I32(self.step_count as i32)
            }
            (FOLLOW_CELL_LENGTH, RtValue::Bool(follow)) => {
                self.follow_cell_length = follow;
                value
            }
            // A request, acted on at the next sample and clamped into the
            // bank then (a bank written with it may land after it); it reads
            // back as the cell asked for.
            (SELECT_CELL, RtValue::I32(cell)) => {
                let cell = cell.clamp(0, MAX_SEQUENCES as i32 - 1);
                self.requested = Some(cell as usize);
                RtValue::I32(cell)
            }
            (WAIT_FOR_CYCLE_END, RtValue::Bool(wait)) => {
                self.wait_for_cycle_end = wait;
                value
            }
            (NEXT_CELL, RtValue::F32(trigger)) => {
                if trigger > 0.5 {
                    self.next_requested = self.next_requested.saturating_add(1);
                }
                RtValue::F32(0.0)
            }
            (GRACE_VELOCITY, RtValue::F32(scale)) => {
                self.voice.grace_velocity = scale.clamp(0.0, 1.0);
                RtValue::F32(self.voice.grace_velocity)
            }
            _ => return SHARED.apply(&mut self.voice, control, value),
        })
    }

    /// Takes a written bank from the next sample: the step playing keeps
    /// sounding, and the next clock edge reads the new bank (a rest past a
    /// cell's end, as ever).
    pub(super) fn apply_bank(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        if control != CELLS {
            return Err((Refusal::Unsupported, payload));
        }
        match payload.downcast::<Bank>() {
            Ok(bank) => Ok(self.adopt_bank(bank).into()),
            Err(payload) => Err((Refusal::Invalid, payload)),
        }
    }

    /// Takes `bank` whole, from the next sample, returning the bank it
    /// replaces for retiring. The playing and waiting cells, and the
    /// selection, are clamped into it. Allocation-, free- and lock-free.
    pub(super) fn adopt_bank(&mut self, bank: Shared<Bank>) -> Shared<Bank> {
        let replaced = std::mem::replace(&mut self.sequences, bank);
        let len = self.sequences.len();
        self.cells.publish(CELL_COUNT, RtValue::I32(len as i32));

        if len == 0 {
            self.pending_sequence = None;
            self.current_step = 0;
            self.voice.silence();
            self.set_loop_count(0);
        }

        self.current_sequence = normalize_sequence_index(self.current_sequence, len);
        self.pending_sequence = self
            .pending_sequence
            .map(|index| normalize_sequence_index(index, len));
        self.selected = normalize_sequence_index(self.selected, len);
        self.set_cell(self.current_sequence);
        replaced
    }
}
