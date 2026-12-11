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
//!
//! A voice a shrink drops that rings out is summed by the instance itself,
//! at the gain its channel was last heard at ([`Mixer::heard_left`]); its
//! channel's departure is dropped ([`Mixer::keep_heard`]), so it is not
//! heard twice. One the instance later stops ringing leaves as a channel
//! does ([`Mixer::depart_voice`]).

use super::tail::Heard;
use super::Mixer;
use crate::modules::divisi::MAX_VOICES;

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

    /// Channel `ch`'s left gain as last heard (its level and pan), and the
    /// master's. Audio thread.
    pub(crate) fn heard_left(&self, ch: usize) -> (f32, f32) {
        let mut pan = self.pan_gains[ch];
        let level = self.levels[ch].value();
        (
            level * pan.at(self.pans[ch].value()).left,
            self.master.value(),
        )
    }

    /// The voice whose departure waits on channel `ch` goes on being heard
    /// elsewhere (the channel may be fed by a new voice by now): the tail
    /// waiting for it is dropped. Audio thread.
    pub(crate) fn keep_heard(&mut self, ch: usize) {
        self.tails.cover(ch);
    }

    /// The voice whose departure waits on channel `ch`, kept heard (see
    /// [`keep_heard`](Self::keep_heard)), leaves another way: the departure
    /// is dropped, so no mixer carrying this one on plays it. Audio thread.
    pub(crate) fn forget_heard(&mut self, ch: usize) {
        self.tails.forget(ch);
    }

    /// What this mixer last heard of channel `ch`'s input. Audio thread.
    pub(crate) fn channel_heard(&self, ch: usize) -> Heard {
        self.tails.heard(ch)
    }

    /// A voice summed elsewhere at left gain `gain` (before the master),
    /// last `heard` as [`Heard::after`] follows it, leaves as a channel
    /// this mixer lost would. Audio thread.
    pub(crate) fn depart_voice(&mut self, heard: Heard, gain: f32) {
        let from = MAX_VOICES.max(self.channels);
        self.tails.depart_spare(from, heard, (gain, gain));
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
