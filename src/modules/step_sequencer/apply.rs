//! How the step sequencer applies its declared controls and its pattern, on
//! the thread that runs it: allocation-, free- and lock-free.

use super::*;

impl StepSequencer {
    pub(super) fn apply_control(
        &mut self,
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        Ok(match (control, value) {
            (ROOT_NOTE, RtValue::I32(note)) => {
                self.voice.root_note = note.clamp(0, 127) as u8;
                RtValue::I32(i32::from(self.voice.root_note))
            }
            (STEP_COUNT, RtValue::I32(count)) => {
                self.step_count = count.clamp(1, MAX_STEPS) as usize;
                RtValue::I32(self.step_count as i32)
            }
            (GATE_LENGTH, RtValue::F32(length)) => {
                self.gate_length = length.clamp(0.0, 1.0);
                RtValue::F32(self.gate_length)
            }
            (MODE, RtValue::U32(mode @ 0..=1)) => {
                self.one_shot = mode == 1;
                value
            }
            (GRACE_DURATION, RtValue::F32(seconds)) => {
                let seconds = seconds.clamp(MIN_GRACE_DURATION, MAX_GRACE_DURATION);
                self.voice.set_grace_duration(seconds);
                RtValue::F32(seconds)
            }
            (GRACE_PLACEMENT, RtValue::U32(placement @ 0..=1)) => {
                self.voice.grace_on_beat = placement == 1;
                value
            }
            (MODE | GRACE_PLACEMENT, RtValue::U32(_)) => return Err(Refusal::Invalid),
            _ => return Err(Refusal::Unsupported),
        })
    }

    /// Takes a written pattern from the next sample: the step playing keeps
    /// sounding, and the next clock edge reads the new pattern (a rest past
    /// its end, as ever).
    pub(super) fn apply_pattern(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        if control != PATTERN {
            return Err((Refusal::Unsupported, payload));
        }
        match payload.downcast::<Vec<Step>>() {
            Ok(pattern) => Ok(std::mem::replace(&mut self.pattern, pattern).into()),
            Err(payload) => Err((Refusal::Invalid, payload)),
        }
    }
}
