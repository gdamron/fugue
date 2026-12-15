//! Playing frame by frame: each frame strikes on a rising gate, moves the
//! damper and plays the strings.

use super::live::TICK;
use super::{StruckString, GATE_IN, IMPACT, OUTPUT};

impl StruckString {
    /// Plays `frames` frames.
    pub(super) fn run(&mut self, frames: usize) {
        for i in 0..frames {
            if self.tick == 0 {
                self.follow_frequency(i);
                self.refresh();
            }
            self.tick += 1;
            if self.tick == TICK {
                self.tick = 0;
            }
            let gate = self.inputs[GATE_IN][i];
            let high = gate > 0.0;
            if high && !self.gate_high {
                self.strike(i);
            }
            self.gate_high = high;
            let damper = self.step_damper();
            let (sound, force) = self.strings.frame(&self.losses, damper, i);
            // The strings' average, so a note is as loud whatever their
            // number.
            let sound = sound * self.share;
            let level = self.level.next_value();
            self.audio[i] = (sound * OUTPUT * level).clamp(-1.0, 1.0);
            self.impact[i] = (force * IMPACT * level).min(1.0);
        }
        self.heard |= frames > 0;
    }
}
