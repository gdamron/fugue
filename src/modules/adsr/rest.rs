//! What an envelope says so the development instance holding it can rest
//! (see `crate::traits::rest`): once its release has reached zero and its
//! gate is low, it plays nothing and keeps no time until the gate rises.

use super::{Adsr, EnvelopePhase, GATE_IN};
use crate::traits::rest::{Ports, Skip};

/// `gate`, by bit.
const GATE: Ports = 1 << GATE_IN;

impl Adsr {
    /// At rest when idle with its gate low.
    fn at_rest(&self) -> bool {
        self.phase == EnvelopePhase::Idle && !self.last_gate_high
    }

    /// Still while idle and the gate holds; never otherwise, since every
    /// other stage moves on each frame.
    pub(super) fn rest_skip(&self) -> Skip {
        if self.at_rest() {
            Skip::Still(GATE)
        } else {
            Skip::Never
        }
    }

    /// Silent while idle and the gate stays quiet.
    pub(super) fn rest_silent_while(&self) -> Option<Ports> {
        self.at_rest().then_some(GATE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::rest::Unbounded;
    use crate::Module;

    #[test]
    fn rests_only_once_the_release_has_ended() {
        let mut env = Adsr::new(48_000);
        assert_eq!(env.skip(&Unbounded), Skip::Still(GATE));
        assert_eq!(env.silent_while(0), Some(GATE));

        env.set_input("gate", 1.0).unwrap();
        env.process(64);
        assert_eq!(env.skip(&Unbounded), Skip::Never);
        assert_eq!(env.silent_while(0), None);

        env.set_input("gate", 0.0).unwrap();
        env.process(1);
        assert_eq!(env.skip(&Unbounded), Skip::Never, "releasing");
        for _ in 0..1_000 {
            env.process(64);
        }
        assert_eq!(env.skip(&Unbounded), Skip::Still(GATE));
        assert_eq!(env.output_block(0)[0], 0.0);
    }
}
