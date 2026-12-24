//! How the strings lose energy, which moves while they ring: `decay`,
//! `brightness`, `mute` and `release` glide, and the strings' losses are
//! worked out again from them on a fixed grid of frames, whatever the
//! block size, so a render is the same at any. The damper follows the gate
//! frame by frame.

use super::controls::UNDAMPED;
use super::voicing::{self, per_pass};
use super::StruckString;
use crate::dsp::physical::MAX_STRINGS;

/// Frames between workings-out of the strings' losses: 0.33 ms at 48 kHz.
pub(super) const TICK: usize = 16;

/// How long a write to a live setting glides, in seconds: landing at once
/// would step the sound.
const GLIDE_SECONDS: f32 = 0.01;

/// How long the damper takes to come down on the strings, or lift, in
/// seconds.
const DAMPER_SECONDS: f32 = 0.008;

/// Ticks a live setting's glide takes at `sample_rate`.
pub(super) fn glide_ticks(sample_rate: f32) -> u32 {
    ((sample_rate * GLIDE_SECONDS / TICK as f32).round() as u32).max(1)
}

impl StruckString {
    /// Moves the live settings one tick on and, when any moved or the
    /// strings changed, works their losses out again.
    pub(super) fn refresh(&mut self) {
        let gliding = self.losses_gliding();
        let decay = self.decay.next_value();
        let brightness = self.brightness.next_value();
        let mute = self.mute.next_value();
        let release = self.release.next_value();
        if !(gliding || std::mem::take(&mut self.stale)) {
            return;
        }
        let rate = self.sample_rate;
        let pitch = self.stringing.pitch;
        let rates = voicing::rates(self.key, decay);
        let own = rates.own + voicing::mute_loss(mute);
        let mut gain = [0.0; MAX_STRINGS];
        for (gain, &pitch) in gain.iter_mut().zip(self.strings.pitches()) {
            *gain = per_pass(own, pitch, rate);
        }
        self.losses.gain = gain;
        self.losses.coupling =
            (1.0 - per_pass(rates.shared, pitch, rate)) / self.strings.count() as f32;
        self.losses.bright = voicing::bright(pitch, rate, brightness, mute);
        self.damped = per_pass(voicing::damper_loss(release, UNDAMPED), pitch, rate);
    }

    /// One frame of the damper: down toward the strings while the gate is
    /// low, up while it is high, in a straight line that arrives exactly.
    /// What a pass keeps under it.
    #[inline]
    pub(super) fn step_damper(&mut self) -> f32 {
        let step = 1.0 / (DAMPER_SECONDS * self.sample_rate);
        self.damper = match self.gate_high {
            true => (self.damper - step).max(0.0),
            false => (self.damper + step).min(1.0),
        };
        1.0 - self.damper * (1.0 - self.damped)
    }

    /// Whether a setting the strings' losses follow is still gliding.
    fn losses_gliding(&self) -> bool {
        self.decay.is_gliding()
            || self.brightness.is_gliding()
            || self.mute.is_gliding()
            || self.release.is_gliding()
    }

    /// Whether a live setting or the damper is still moving.
    pub(super) fn live_moving(&self) -> bool {
        self.losses_gliding()
            || self.level.is_gliding()
            || self.stale
            || self.damper != if self.gate_high { 0.0 } else { 1.0 }
    }
}
