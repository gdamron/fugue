//! What divisi says so the development instance holding it can rest (see
//! `crate::traits::rest`), so an instance playing several voices rests with
//! them: it changes only on its gate's edges and as `note_off` says that a
//! note ends, and a voice it holds no note on gets a gate that stays low
//! until the gate rises.

use super::{Divisi, GATE_IN, NOTE_OFF_IN};
use crate::traits::rest::{Ports, Skip};

/// `gate`, by bit.
const GATE: Ports = 1 << GATE_IN;
/// `note_off`, by bit; unpatched, it always holds.
const NOTE_OFF: Ports = 1 << NOTE_OFF_IN;

impl Divisi {
    /// Still while its gate and `note_off` hold: no change. Never while a
    /// voice's gate ended the last block short of the level it holds (a
    /// stolen voice's dip on the block's last frame): the next block
    /// raises it with the gate held.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.gates_settled {
            Skip::Still(GATE | NOTE_OFF)
        } else {
            Skip::Never
        }
    }

    /// A voice's `gate` output is silent while it holds no note and the
    /// gate stays quiet; every other output carries what it latched.
    pub(super) fn rest_silent_while(&self, output: usize) -> Option<Ports> {
        let voice = output.checked_sub(self.voices)?;
        let quiet =
            voice < self.voices && self.gate_state[voice] == 0.0 && self.last_gate_in <= 0.5;
        quiet.then_some(GATE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::rest::Unbounded;
    use crate::Module;

    #[test]
    fn a_voice_holding_no_note_has_a_silent_gate() {
        let mut divisi = Divisi::new(2);
        assert_eq!(divisi.skip(&Unbounded), Skip::Still(GATE | NOTE_OFF));
        assert_eq!(divisi.silent_while(0), None, "frequency.0");
        assert_eq!(divisi.silent_while(2), Some(GATE), "gate.0");
        assert_eq!(divisi.silent_while(3), Some(GATE), "gate.1");
        assert_eq!(divisi.silent_while(4), None, "velocity.0");

        divisi.set_input("gate", 1.0).unwrap();
        divisi.process(4);
        assert_eq!(divisi.silent_while(2), None, "voice 0 holds a note");
        assert_eq!(divisi.silent_while(3), None, "the gate is high");
        divisi.set_input("gate", 0.0).unwrap();
        divisi.process(4);
        assert_eq!(divisi.silent_while(2), Some(GATE));
        assert_eq!(divisi.silent_while(3), Some(GATE));
    }

    /// A block whose gate ends NaN, 0, 1 strands the held voice (NaN fires
    /// no note-off) and steals it back on the last frame: its gate dips
    /// there and rises at the next block's start, the gate held. Still
    /// would say the next block plays what this one ended on.
    #[test]
    fn a_strike_stealing_a_voice_on_the_last_frame_is_not_still() {
        let mut divisi = Divisi::new(1);
        divisi.set_input("gate", 1.0).unwrap();
        divisi.process(4);
        assert_eq!(divisi.skip(&Unbounded), Skip::Still(GATE | NOTE_OFF));

        let block = [1.0, f32::NAN, 0.0, 1.0];
        divisi.input_block_mut(1)[..4].copy_from_slice(&block);
        divisi.process(4);
        assert_eq!(divisi.output_block(1)[..4], [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(divisi.skip(&Unbounded), Skip::Never);
        assert_eq!(divisi.silent_while(1), None, "the voice holds a note");

        // The gate held, the voice's gate rises: then it is still again.
        divisi.input_block_mut(1)[..4].fill(1.0);
        divisi.process(4);
        assert_eq!(divisi.output_block(1)[..4], [1.0; 4]);
        assert_eq!(divisi.skip(&Unbounded), Skip::Still(GATE | NOTE_OFF));
    }
}
