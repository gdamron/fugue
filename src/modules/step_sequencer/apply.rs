//! How the step sequencer applies its declared controls and its pattern, on
//! the thread that runs it: allocation-, free- and lock-free.

use super::*;

impl StepSequencer {
    pub(super) fn apply_control(
        &mut self,
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        match (control, value) {
            (STEP_COUNT, RtValue::I32(count)) => {
                self.step_count = count.clamp(1, MAX_STEPS) as usize;
                Ok(RtValue::I32(self.step_count as i32))
            }
            _ => SHARED.apply(&mut self.voice, control, value),
        }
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
