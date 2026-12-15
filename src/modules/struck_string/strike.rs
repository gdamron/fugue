//! The strike: what the hammer and the stringing are is read from the
//! inputs (or, unpatched, the controls) at the frame the gate rises, and a
//! ringing note keeps what it was struck with. Strings laid out alike are
//! struck as they are, still moving; strings laid out anew (another pitch
//! or stringing) are taken over: silenced, with what they were playing
//! faded out over a few milliseconds.

use std::f32::consts::TAU;

use super::controls::{
    BRIGHTNESS, DECAY, DETUNE, FREQUENCY, HARDNESS, HIGHEST_HZ, LEVEL, LOWEST_HZ, MIDDLE, MUTE,
    NEAREST_END, POSITION, RELEASE, SHORTEST_RELEASE, STIFFNESS, STRING_COUNT, UNDAMPED, VELOCITY,
    WEIGHT, WIDEST_DETUNE,
};
use super::voicing::{self, FASTEST};
use super::{
    StruckString, DETUNE_IN, FREQUENCY_IN, HARDNESS_IN, POSITION_IN, STIFFNESS_IN, VELOCITY_IN,
    WEIGHT_IN,
};
use crate::control_request::{ControlIndex, Refusal, RtValue};
use crate::dsp::physical::{Felt, Strike, Stringing, MAX_STRINGS};
use crate::dsp::{declick_step, LinearRamp};

impl StruckString {
    /// What input `port` holds at frame `i` when it is patched and finite,
    /// clamped to `low`..`high`; the control's `value` otherwise.
    fn read(&self, port: usize, i: usize, value: f32, low: f32, high: f32) -> f32 {
        let x = self.inputs[port][i];
        if self.connected[port] && x.is_finite() {
            x.clamp(low, high)
        } else {
            value
        }
    }

    /// The pitch at frame `i`, in Hz.
    fn frequency_at(&self, i: usize) -> f32 {
        self.read(FREQUENCY_IN, i, self.frequency, LOWEST_HZ, HIGHEST_HZ)
    }

    /// What the strings are at frame `i`.
    fn stringing_at(&self, i: usize) -> Stringing {
        let hz = self.frequency_at(i);
        let key = voicing::key_of(hz);
        let stiffness = self.read(STIFFNESS_IN, i, self.stiffness, 0.0, 1.0);
        Stringing {
            pitch: TAU * hz / self.sample_rate,
            stiffness: voicing::stiffness(key, stiffness),
            position: self.read(POSITION_IN, i, self.position, NEAREST_END, MIDDLE),
            count: self.string_count,
            detune: self.read(DETUNE_IN, i, self.detune, 0.0, WIDEST_DETUNE),
            back: self.back,
        }
    }

    /// Lays the strings out for `stringing` from frame `i`, taking over
    /// whatever they were playing.
    fn lay_out(&mut self, stringing: Stringing, i: usize) {
        if self.last_sound != 0.0 || self.takeover_left > 0.0 {
            // What was playing fades from where it was, so the new strings
            // start without a step.
            self.takeover = self.last_sound;
            self.takeover_left = 1.0;
        }
        self.strings.retune(&stringing, i);
        self.stringing = stringing;
        self.share = 1.0 / self.strings.count() as f32;
        self.key = voicing::key_of(stringing.pitch * self.sample_rate / TAU);
        self.stale = true;
        self.refresh();
    }

    /// Until their first strike, the strings take the stringing at frame
    /// `i` whenever it changes.
    pub(super) fn follow_frequency(&mut self, i: usize) {
        if self.struck {
            return;
        }
        let stringing = self.stringing_at(i);
        if stringing != self.stringing || self.losses.gain[0] == 0.0 {
            self.lay_out(stringing, i);
        }
    }

    /// Strikes at frame `i`.
    pub(super) fn strike(&mut self, i: usize) {
        let stringing = self.stringing_at(i);
        if stringing != self.stringing {
            self.lay_out(stringing, i);
        }
        self.struck = true;
        let velocity = match self.inputs[VELOCITY_IN][i] {
            x if self.connected[VELOCITY_IN] && x.is_finite() && x > 0.0 => x.min(1.0),
            _ => self.velocity,
        };
        let hardness = self.read(HARDNESS_IN, i, self.hardness, 0.0, 1.0);
        let weight = self.read(WEIGHT_IN, i, self.weight, 0.0, 1.0);
        let hammer = voicing::hammer(self.key, hardness, weight);
        self.strings.strike(&Strike {
            felt: Felt {
                mass: hammer.mass,
                stiffness: hammer.stiffness,
                exponent: hammer.exponent,
                give: 0.0,
            },
            speed: (velocity * FASTEST) as f64,
            impedance: hammer.impedance,
            imbalance: hammer.imbalance,
        });
    }

    /// The step a takeover's fade moves each frame.
    pub(super) fn takeover_step(&self) -> f32 {
        declick_step(self.sample_rate)
    }

    /// Applies a control write.
    pub(super) fn apply_control(
        &mut self,
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        let applied = match (control, value) {
            (STRING_COUNT, RtValue::I32(count)) => {
                let count = count.clamp(1, MAX_STRINGS as i32);
                self.string_count = count as usize;
                RtValue::I32(count)
            }
            (_, RtValue::F32(v)) => RtValue::F32(self.apply_number(control, v)?),
            _ => return Err(Refusal::Unsupported),
        };
        Ok(applied)
    }

    fn apply_number(&mut self, control: ControlIndex, v: f32) -> Result<f32, Refusal> {
        let unit = v.clamp(0.0, 1.0);
        let heard = self.heard;
        let glide = |ramp: &mut LinearRamp, value: f32| {
            if heard {
                ramp.set_target(value);
            } else {
                ramp.snap(value);
            }
            value
        };
        Ok(match control {
            FREQUENCY => {
                self.frequency = v.clamp(LOWEST_HZ, HIGHEST_HZ);
                self.frequency
            }
            VELOCITY => {
                self.velocity = unit;
                unit
            }
            HARDNESS => {
                self.hardness = unit;
                unit
            }
            WEIGHT => {
                self.weight = unit;
                unit
            }
            POSITION => {
                self.position = v.clamp(NEAREST_END, MIDDLE);
                self.position
            }
            STIFFNESS => {
                self.stiffness = unit;
                unit
            }
            DETUNE => {
                self.detune = v.clamp(0.0, WIDEST_DETUNE);
                self.detune
            }
            DECAY => glide(&mut self.decay, unit),
            BRIGHTNESS => glide(&mut self.brightness, unit),
            MUTE => glide(&mut self.mute, unit),
            RELEASE => glide(&mut self.release, v.clamp(SHORTEST_RELEASE, UNDAMPED)),
            LEVEL => {
                self.level.set_target(unit);
                unit
            }
            _ => return Err(Refusal::Unsupported),
        })
    }
}
