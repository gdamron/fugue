//! The edge that strikes a voice.

/// A strike: a frame above 0.3 once the gate has fallen below 0.1, so a
/// slow or noisy edge strikes once.
#[derive(Default)]
pub(crate) struct StrikeEdge {
    high: bool,
}

impl StrikeEdge {
    /// Whether `gate`, the next frame, strikes.
    #[inline]
    pub fn struck(&mut self, gate: f32) -> bool {
        if self.high {
            if gate < 0.1 {
                self.high = false;
            }
            false
        } else {
            self.high = gate > 0.3;
            self.high
        }
    }

    /// Whether the last strike is still held.
    pub fn is_held(&self) -> bool {
        self.high
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strike_needs_the_gate_to_fall_back() {
        let mut edge = StrikeEdge::default();
        let strikes: Vec<bool> = [0.0, 0.2, 0.5, 0.2, 0.9, 0.05, 0.4]
            .iter()
            .map(|gate| edge.struck(*gate))
            .collect();
        assert_eq!(strikes, [false, false, true, false, false, false, true]);
        assert!(edge.is_held());
        edge.struck(0.0);
        assert!(!edge.is_held());
    }
}
