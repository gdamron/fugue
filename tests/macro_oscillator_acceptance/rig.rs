//! The models in their fixed order, and a voice settled on one.

#[path = "../support/macro_voice.rs"]
mod macro_voice;

pub use macro_voice::hann_peak_near as peak_near;
pub use macro_voice::{
    assert_bounded, cents, full_range, max_step, peak, seconds, voice, Input, Stress, Voice, BLOCK,
    SRF,
};

/// The fixed order in which the spec adds models.
pub const MODEL_ORDER: [&str; 7] = [
    "virtual_analog",
    "waveshaping",
    "fm",
    "grain_formant",
    "additive",
    "chords",
    "speech",
];

/// A voice on model `position` at `hz`, rendered past its start transient.
pub fn settled(position: usize, hz: f32) -> Voice {
    macro_voice::settled(position, &[("frequency", hz)])
}
