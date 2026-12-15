//! Physical models of ringing bodies: a plucked string and a bank of modes,
//! shared by the resonator and the macro oscillator, and the stiff strings
//! of a note with the felt hammer that strikes them.

use crate::dsp::exp2;

// What the struck string's bridge and rest use comes into use as they
// follow.
#[allow(dead_code)]
mod felt_hammer;
mod modal;
#[allow(dead_code)]
mod stiff_string;
mod string;
#[allow(dead_code)]
mod unison;

pub(crate) use felt_hammer::Felt;
pub(crate) use modal::{ModalSettings, ModalVoice, MAX_MODES};
pub(crate) use string::{KarplusString, StringSettings};
pub(crate) use unison::{Losses, Strike, Stringing, Unison, MAX_STRINGS};

/// The time the fundamental takes to fall 60 dB at `damping` 0, and how
/// many octaves of time the damping curve spans.
const SHORTEST_T60: f32 = 0.07;
const T60_OCTAVES: f32 = 8.0;

/// The time the fundamental takes to fall 60 dB at `damping` (0 to 1):
/// 0.07 s at 0, about 4.5 s at 0.5 and 18 s at 1, rising fastest at the
/// short end.
pub(crate) fn t60_seconds(damping: f32) -> f32 {
    let d = damping.clamp(0.0, 1.0);
    SHORTEST_T60 * exp2(T60_OCTAVES * d * (2.0 - d))
}
