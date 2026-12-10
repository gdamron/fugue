//! A mixer summing the voices of a development instance, rebuilt with
//! another channel count as the instance's voice count changes while it
//! plays (see `crate::invention::development::carry`).
//!
//! It carries on as any rebuilt mixer does ([`Mixer::carry_on_from`]), but
//! a channel the old mixer did not have starts at its level rather than
//! fading in from silence: its voice is new and silent, so nothing it plays
//! may be lost to a fade, a note struck on it at once included. The caller
//! marks the channels whose voices moved across connected again, as their
//! sources are the same voices.

use super::Mixer;

impl Mixer {
    /// Carries on from `previous` (see the module docs). Audio thread:
    /// allocates nothing.
    pub(crate) fn carry_voices_from(&mut self, previous: &Mixer) {
        if !self.carry_on_from(previous) {
            return;
        }
        for ch in previous.heard.min(self.channels)..self.channels {
            self.levels[ch].snap(self.level_targets[ch]);
            self.pans[ch].snap(self.pan_targets[ch]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::left_outputs;
    use super::*;
    use crate::Module;

    #[test]
    fn a_channel_the_old_mixer_lacked_plays_at_its_level_at_once() {
        let mut two = Mixer::new(2);
        left_outputs(&mut two, 4);
        let mut four = Mixer::new(4);
        four.carry_voices_from(&two);
        for ch in 0..2 {
            four.set_input_connected(ch, true);
        }
        four.set_input("audio.3", 1.0).unwrap();
        four.process(1);
        let centred = 2.0_f32.sqrt().recip();
        let first = four.get_output("audio_left").unwrap();
        assert!((first - centred).abs() < 1e-6, "{first}");
    }

    #[test]
    fn a_mixer_that_never_played_hands_on_nothing() {
        let two = Mixer::new(2);
        let mut four = Mixer::new(4);
        four.carry_voices_from(&two);
        assert_eq!(four.heard, 0);
    }
}
