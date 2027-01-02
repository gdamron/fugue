//! What a `divisi` rebuilt at another voice count takes over from the one
//! it replaces, for a development instance whose voice count changes while
//! it plays (see `crate::invention::development::carry`), or whose
//! `reuse_pitch` changes (at the same count). Only those changes call it:
//! a `divisi` swapped on its own starts fresh.
//!
//! Voices `0..min(old, new)` keep their latched pitch, level and gate and
//! the strike that last claimed them. The next note goes where it would
//! have gone in a pool that had always been the new size, as far as the
//! old pool's history allows: a grown pool whose old voices have all been
//! struck plays its new, never-struck voices next; one that has not yet
//! gone round carries on from its cursor. A shrunk pool wraps its cursor.
//! A note held on a voice that went is still the one the next gate-off
//! ends: the instance rings that voice out, and reads the gate-off's frame
//! here ([`Divisi::away_released`]). With `note_off` wired, every held note
//! that went ends as that names it ([`Divisi::left_ended`]).

use super::Divisi;

impl Divisi {
    /// Takes over `previous`'s allocation for the voices both have. Audio
    /// thread: copies into what was sized at build, allocating nothing.
    pub(crate) fn carry_voices_from(&mut self, previous: &Divisi) {
        let kept = self.voices.min(previous.voices);
        self.latched_frequency[..kept].copy_from_slice(&previous.latched_frequency[..kept]);
        self.latched_velocity[..kept].copy_from_slice(&previous.latched_velocity[..kept]);
        self.gate_state[..kept].copy_from_slice(&previous.gate_state[..kept]);
        self.struck_at[..kept].copy_from_slice(&previous.struck_at[..kept]);
        self.strikes = previous.strikes;
        self.last_gate_in = previous.last_gate_in;
        self.gates_settled = previous.gates_settled;
        self.carry_chords_from(previous, kept);
        let gone_round = previous.struck_at[..previous.voices]
            .iter()
            .all(|&stamp| stamp != 0);
        self.cursor = if self.voices > previous.voices && gone_round {
            previous.voices
        } else {
            previous.cursor % self.voices
        };
        // The voice holding the last note went, here or in an earlier
        // carry: no kept voice is gated by it, and the next gate-off is
        // that voice's, wherever it rings out.
        let held = previous.active < previous.voices;
        let went = held && previous.active >= self.voices;
        self.away = previous.away || (went && previous.gate_state[previous.active] > 0.5);
        self.active = match held && !went {
            true => previous.active,
            false => self.voices,
        };
    }

    /// Voice `v`'s latched pitch, level and gate. `v` must be in the pool.
    pub(crate) fn latched(&self, v: usize) -> (f32, f32, f32) {
        (
            self.latched_frequency[v],
            self.latched_velocity[v],
            self.gate_state[v],
        )
    }

    /// Whether voice `v` holds the most recent note, its gate still high.
    pub(crate) fn holds_last_note(&self, v: usize) -> bool {
        self.active == v && self.gated(v)
    }

    /// Whether voice `v` holds a note that is still to be ended: the most
    /// recent, or with `note_off` wired any.
    pub(crate) fn holds_note(&self, v: usize) -> bool {
        self.holds_last_note(v) || (self.ends_by_note() && self.gated(v))
    }

    fn gated(&self, v: usize) -> bool {
        v < self.voices && self.gate_state[v] > 0.5
    }

    /// The frame of the last block's gate-off for a note held on a voice
    /// that left the pool in a carry, if one came.
    pub(crate) fn away_released(&self) -> Option<usize> {
        self.away_off
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Module;

    /// Plays `notes` note-ons (each with its note-off) through `divisi`,
    /// one a block, at pitches 100, 200, ...
    fn strike(divisi: &mut Divisi, notes: usize) {
        for n in 0..notes {
            divisi
                .set_input("frequency", 100.0 * (n + 1) as f32)
                .unwrap();
            divisi.set_input("gate", 1.0).unwrap();
            divisi.process(4);
            divisi.set_input("gate", 0.0).unwrap();
            divisi.process(4);
        }
    }

    /// The voice the next note-on goes to.
    fn next_voice(divisi: &mut Divisi) -> usize {
        divisi.set_input("frequency", 999.0).unwrap();
        divisi.set_input("gate", 1.0).unwrap();
        divisi.process(4);
        divisi.active
    }

    #[test]
    fn a_grown_pool_that_has_not_gone_round_carries_on_from_its_cursor() {
        let mut eight = Divisi::new(8);
        strike(&mut eight, 5);
        let mut sixteen = Divisi::new(16);
        sixteen.carry_voices_from(&eight);
        assert_eq!(sixteen.latched_frequency[..5], eight.latched_frequency[..5]);
        assert_eq!(next_voice(&mut sixteen), 5);
    }

    #[test]
    fn a_grown_pool_that_has_gone_round_plays_its_new_voices_next() {
        for reuse in [false, true] {
            let mut eight = Divisi::new(8).with_pitch_reuse(reuse);
            strike(&mut eight, 10);
            let mut sixteen = Divisi::new(16).with_pitch_reuse(reuse);
            sixteen.carry_voices_from(&eight);
            assert_eq!(next_voice(&mut sixteen), 8, "reuse_pitch {reuse}");
        }
    }

    #[test]
    fn a_note_held_on_a_voice_a_shrink_drops_is_ended_where_it_went() {
        let mut sixteen = Divisi::new(16);
        strike(&mut sixteen, 10);
        sixteen.set_input("gate", 1.0).unwrap();
        sixteen.process(4);
        assert_eq!(sixteen.active, 10);
        assert!(sixteen.holds_last_note(10));
        let mut eight = Divisi::new(8);
        eight.carry_voices_from(&sixteen);
        eight.set_input("gate", 1.0).unwrap();
        eight.process(4);
        assert_eq!(eight.away_released(), None, "still held");
        eight.set_input("gate", 0.0).unwrap();
        eight.process(4);
        assert!(eight.gate_state.iter().all(|&gate| gate == 0.0));
        assert_eq!(eight.away_released(), Some(0));
        assert_eq!(eight.cursor, 3);
        // Ended once only.
        eight.process(4);
        assert_eq!(eight.away_released(), None);
    }

    #[test]
    fn a_note_away_stays_away_through_a_grow() {
        let mut sixteen = Divisi::new(16);
        strike(&mut sixteen, 10);
        sixteen.set_input("gate", 1.0).unwrap();
        sixteen.process(4);
        let mut eight = Divisi::new(8);
        eight.carry_voices_from(&sixteen);
        let mut grown = Divisi::new(16);
        grown.carry_voices_from(&eight);
        assert_eq!(grown.active, 16, "no voice of the grown pool holds it");
        grown.set_input("gate", 0.0).unwrap();
        grown.process(4);
        assert_eq!(grown.away_released(), Some(0));
        assert!(grown.gate_state.iter().all(|&gate| gate == 0.0));
    }

    #[test]
    fn a_released_note_on_a_voice_that_went_is_not_away() {
        let mut sixteen = Divisi::new(16);
        strike(&mut sixteen, 11);
        let mut eight = Divisi::new(8);
        eight.carry_voices_from(&sixteen);
        eight.set_input("gate", 1.0).unwrap();
        eight.process(4);
        eight.set_input("gate", 0.0).unwrap();
        eight.process(4);
        assert_eq!(eight.away_released(), None);
    }
}
