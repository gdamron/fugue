//! How a voice falls asleep, by itself or because its tail is retired
//! (see `super::super::retire`).

use super::{Voices, Wake, MODAL, STRING, SYMPATHETIC, VOICES};
use crate::dsp::physical::KarplusString;

impl Voices {
    /// Puts voice `v`'s `model` to sleep: silenced and costing nothing
    /// until it is struck again.
    pub(super) fn sleep(&mut self, v: usize, model: usize) {
        self.wake[v][model] = Wake::default();
        match model {
            MODAL => self.modal[v].reset(),
            STRING => self.string[v].reset(),
            _ => {
                self.sympathetic[v]
                    .iter_mut()
                    .for_each(KarplusString::reset);
                self.sympathetic_ringing[v] = 0;
            }
        }
    }

    /// Whether any voice of any model is ringing.
    pub(in crate::modules::resonator) fn awake(&self) -> bool {
        self.wake.iter().flatten().any(|w| w.awake)
    }

    /// Whether clearing every voice now changes nothing heard later but
    /// their tails: no `string` voice rings (its loop draws noise every
    /// frame it rings), nor, with the internal exciter (`internal`), any
    /// sympathetic voice (its answering strings wobble as they ring).
    pub(in crate::modules::resonator) fn clearable(&self, internal: bool) -> bool {
        self.wake
            .iter()
            .all(|w| !w[STRING].awake && !(internal && w[SYMPATHETIC].awake))
    }

    /// Puts every voice to sleep as it falls asleep by itself, and empties
    /// what strikes it: excitation filters, input blockers and pluckers.
    /// Each voice's stereo placement arrives where it is going. Pitches,
    /// the wobble's phase and which voice is struck next are left alone.
    pub(in crate::modules::resonator) fn clear(&mut self) {
        for v in 0..VOICES {
            for model in 0..self.wake[v].len() {
                if self.wake[v][model].awake {
                    self.sleep(v, model);
                }
            }
            self.excitation_filter[v].reset();
            self.input_blocker[v].reset();
            // One done playing has emptied its comb already.
            if self.plucker[v].is_sounding() {
                self.plucker[v].reset();
            }
            self.split[v].settle();
        }
    }
}
