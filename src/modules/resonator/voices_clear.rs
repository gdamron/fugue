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

    /// The most frames a sound takes to come round a ringing voice: a
    /// string's loop, for the strings; nothing for the modal body, whose
    /// state is all it holds.
    pub(in crate::modules::resonator) fn longest_pass(&self) -> usize {
        (0..VOICES)
            .filter(|&v| self.wake[v][STRING].awake || self.wake[v][SYMPATHETIC].awake)
            .map(|v| {
                self.string[v]
                    .longest_pass()
                    .max(self.sympathetic[v][0].longest_pass())
            })
            .max()
            .unwrap_or(0)
    }

    /// Whether clearing every voice now changes nothing heard later but
    /// their tails: no `string` voice rings (its loop draws noise every
    /// frame it rings), nor, with the internal exciter (`internal`), any
    /// sympathetic voice (its answering strings wobble as they ring).
    pub(in crate::modules::resonator) fn clearable(&self, internal: bool) -> bool {
        self.wake
            .iter()
            .all(|w| !(w[STRING].awake || (internal && w[SYMPATHETIC].awake)))
    }

    /// Puts every voice to sleep as it falls asleep by itself, and empties
    /// what strikes it under `model`, struck by the internal exciter or not
    /// (`internal`): excitation filters, and for the strings their input
    /// blockers and, struck by the internal exciter, their pluckers. What
    /// `model` passes by keeps what it holds, as it does while the voices
    /// fall asleep by themselves. Each voice's stereo placement arrives
    /// where it is going. Pitches, the wobble's phase and which voice is
    /// struck next are left alone.
    pub(in crate::modules::resonator) fn clear(&mut self, model: usize, internal: bool) {
        let strings = model != MODAL;
        for v in 0..VOICES {
            for model in 0..self.wake[v].len() {
                if self.wake[v][model].awake {
                    self.sleep(v, model);
                }
            }
            self.excitation_filter[v].reset();
            if strings {
                self.input_blocker[v].reset();
            }
            // One done playing has emptied its comb already.
            if strings && internal && self.plucker[v].is_sounding() {
                self.plucker[v].reset();
            }
            self.split[v].settle();
        }
    }
}
