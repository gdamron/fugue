//! What divisi says so the development instance holding it can rest (see
//! `crate::traits::rest`), so an instance playing several voices rests with
//! them: it changes only on its gate's edges, and a voice it holds no note
//! on gets a gate that stays low until the gate rises.

use super::Divisi;
use crate::traits::rest::{Ports, Skip};

/// `gate`, by bit.
const GATE: Ports = 0b010;

impl Divisi {
    /// Still while its gate holds: no edge, no change.
    pub(super) fn rest_skip(&self) -> Skip {
        Skip::Still(GATE)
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
        assert_eq!(divisi.skip(&Unbounded), Skip::Still(GATE));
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
}
