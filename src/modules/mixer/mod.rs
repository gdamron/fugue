//! Mixer module for combining multiple audio signals.
//!
//! The mixer combines multiple input signals with individual level controls
//! and a master output level. This is essential for layering sounds, creating
//! complex timbres, and balancing multiple voices.
//!
//! # Features
//!
//! - 4 input channels (default, configurable 1-64)
//! - Per-channel level control (0.0 to 2.0; 1.0 is unity)
//! - Per-channel equal-power panning (-1.0 left to 1.0 right)
//! - Master output level
//! - CV inputs for dynamic level and pan control
//! - Level, pan and master changes glide over [`GAIN_RAMP_MS`], starting on
//!   the frame the change lands, so moving a fader or a pan never clicks; the
//!   level, pan and master CV inputs stay sample-exact, for gating and
//!   audio-rate panning
//! - A mixer rebuilt by an edit (a reload that changes its config) carries
//!   on from the levels, pans and master its predecessor was playing, so the
//!   rebuild glides rather than steps
//! - A channel an edit removes, or whose input goes with the module that
//!   fed it, fades out over the same glide rather than stopping at once.
//!   Its source is gone, so it carries on from its last samples as it
//!   fades (see `tail`)
//!
//! # Example Invention
//!
//! ```json
//! {
//!   "modules": [
//!     { "id": "osc1", "type": "oscillator", "config": { "waveform": "sawtooth" } },
//!     { "id": "osc2", "type": "oscillator", "config": { "waveform": "square" } },
//!     {
//!       "id": "mixer",
//!       "type": "mixer",
//!       "config": { "channel_count": 2, "levels": [0.5, 0.3], "pans": [-0.3, 0.3] }
//!     },
//!     { "id": "dac", "type": "dac" }
//!   ],
//!   "connections": [
//!     { "from": "osc1", "from_port": "audio", "to": "mixer", "to_port": "audio.0" },
//!     { "from": "osc2", "from_port": "audio", "to": "mixer", "to_port": "audio.1" },
//!     { "from": "mixer", "from_port": "audio_left", "to": "dac", "to_port": "audio_left" },
//!     { "from": "mixer", "from_port": "audio_right", "to": "dac", "to_port": "audio_right" }
//!   ]
//! }
//! ```

use std::any::Any;
use std::f32::consts::FRAC_PI_4;
use std::sync::Arc;

use crate::control_request::{
    apply_declared, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue,
};
use crate::dsp::LinearRamp;
use crate::traits::ControlMeta;
use crate::Module;

use self::controls::{
    level_index, pan_index, Channel, DEFAULT_LEVEL, DEFAULT_PAN, MASTER as MASTER_CONTROL,
    MAX_LEVEL, TABLE,
};
use super::ports::OutputPorts;

mod controls;
mod factory;
mod inputs;
mod skip;
mod tail;
mod voices;

pub use self::factory::MixerFactory;
pub(crate) use self::tail::Heard;

/// Maximum number of mixer channels supported.
pub const MAX_CHANNELS: usize = 64;

/// How long a level, pan or master change takes to arrive. A gain that
/// changes between two samples steps the waveform, which is heard as a click
/// (measured on every fast fader move, on clicking a fader's
/// track and on a cancelled drag's restore). A pan change is a gain change on
/// each side, so it glides the same way. Ten milliseconds removes
/// the step and is still shorter than one frame of a gesture at 60 Hz, so a
/// moving fader never falls behind.
pub const GAIN_RAMP_MS: f32 = 10.0;

/// The sample rate a mixer assumes until told otherwise
/// ([`Mixer::with_sample_rate`]).
pub(crate) const DEFAULT_SAMPLE_RATE: u32 = 48_000;

const OUTPUTS: [&str; 2] = ["audio_left", "audio_right"];

const MS_PER_SECOND: f32 = 1_000.0;

/// The level a rebuilt mixer's channel starts from when the mixer it
/// replaces did not have that channel: it fades in from there.
const UNHEARD_LEVEL: f32 = 0.0;

/// [`GAIN_RAMP_MS`] in frames at `sample_rate`.
pub fn gain_ramp_frames(sample_rate: u32) -> u32 {
    (sample_rate as f32 * GAIN_RAMP_MS / MS_PER_SECOND).round() as u32
}

/// A multi-channel audio mixer.
///
/// Combines multiple audio inputs with individual level controls. Each channel
/// has both a base level (set via configuration) and a CV input for dynamic
/// control, plus a pan control with optional modulation. The final output is a
/// stereo pair summed across all channels and multiplied by the master level.
///
/// # Inputs
///
/// - `audio.0` through `audio.63` - Audio inputs (depending on channel count)
/// - `level.0` through `level.63` - Level CV inputs (multiplied with base level)
/// - `pan.0` through `pan.63` - Pan modulation inputs (added to base pan)
/// - `master` - Master output level CV
///
/// # Outputs
///
/// - `audio_left` - Mixed left-channel output
/// - `audio_right` - Mixed right-channel output
///
/// # Controls
///
/// - `channel_count` - How many channels it has (read-only)
/// - `level.0` through `level.{channel_count - 1}` - Per-channel base levels
/// - `pan.0` through `pan.{channel_count - 1}` - Per-channel base pan positions
/// - `master` - Master output level
///
/// Each is declared, so a write is a request the audio thread applies
/// between blocks; a level or pan past the channel count does not exist.
///
/// # Example
///
/// ```rust,ignore
/// use fugue::modules::mixer::Mixer;
///
/// let mut mixer = Mixer::new(4)
///     .with_level(0, 0.8)   // Channel 1 at 80%
///     .with_level(1, 0.5)   // Channel 2 at 50%
///     .with_pan(0, -0.3)    // Channel 1 left
///     .with_pan(1, 0.3)     // Channel 2 right
///     .with_master(0.7);    // Master at 70%
/// ```
pub struct Mixer {
    channels: usize,
    /// What each control holds, published for control threads.
    cells: Arc<ControlCells>,
    /// The levels, pans and master the controls hold, as last applied.
    level_targets: [f32; MAX_CHANNELS],
    pan_targets: [f32; MAX_CHANNELS],
    master_target: f32,
    /// The levels, pans and master the audio hears, gliding to the
    /// controls'. The pan glides before the pan law, so a glide stays
    /// equal-power all the way.
    levels: [LinearRamp; MAX_CHANNELS],
    pans: [LinearRamp; MAX_CHANNELS],
    master: LinearRamp,
    /// Each channel's last pan and its left and right gains, so the pan law's
    /// cosine and sine are worked out only when the pan moves.
    pan_gains: [PanGains; MAX_CHANNELS],
    /// Which channels this block's mix works out (see `skip`).
    audible: [bool; MAX_CHANNELS],
    /// How many channels' ramps hold what was last heard: the channel count
    /// once a block has played, or what a predecessor handed on before then
    /// (see [`Mixer::carry_on_from`]), which may be more channels than this
    /// mixer has. Zero until then, so the first block starts at the
    /// controls' values.
    heard: usize,
    /// Channels that stopped being heard, playing out.
    tails: tail::Tails,
    input_state: inputs::MixerInputs,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
}

impl Mixer {
    /// Creates a new mixer with the specified number of channels.
    ///
    /// Channel count is clamped to 1-64. Default levels are 1.0 (unity gain).
    pub fn new(channels: usize) -> Self {
        let channels = channels.clamp(1, MAX_CHANNELS);
        let frames = gain_ramp_frames(DEFAULT_SAMPLE_RATE);

        Self {
            channels,
            cells: Arc::new(ControlCells::new(controls::defaults(channels))),
            level_targets: [DEFAULT_LEVEL; MAX_CHANNELS],
            pan_targets: [DEFAULT_PAN; MAX_CHANNELS],
            master_target: DEFAULT_LEVEL,
            levels: [LinearRamp::new(0.0, frames); MAX_CHANNELS],
            pans: [LinearRamp::new(0.0, frames); MAX_CHANNELS],
            master: LinearRamp::new(0.0, frames),
            pan_gains: [PanGains::UNSET; MAX_CHANNELS],
            audible: [true; MAX_CHANNELS],
            heard: 0,
            tails: tail::Tails::new(frames),
            input_state: inputs::MixerInputs::new(channels),
            outputs: OutputPorts::new([0.0; OUTPUTS.len()]),
        }
    }

    /// Times the level, pan and master glides for `sample_rate`. The next
    /// block starts at the controls' values, as the first one does.
    pub fn with_sample_rate(mut self, sample_rate: u32) -> Self {
        let frames = gain_ramp_frames(sample_rate);
        self.levels = [LinearRamp::new(0.0, frames); MAX_CHANNELS];
        self.pans = [LinearRamp::new(0.0, frames); MAX_CHANNELS];
        self.master = LinearRamp::new(0.0, frames);
        self.heard = 0;
        self.tails = tail::Tails::new(frames);
        self
    }

    /// Sets the level for a specific channel (0-indexed).
    pub fn with_level(mut self, channel: usize, level: f32) -> Self {
        self.set_level(channel, level);
        self
    }

    /// Sets the pan for a specific channel (0-indexed).
    pub fn with_pan(mut self, channel: usize, pan: f32) -> Self {
        self.set_pan(channel, pan);
        self
    }

    /// Sets the master output level.
    pub fn with_master(mut self, level: f32) -> Self {
        self.set_master(level);
        self
    }

    /// Sets the level for a specific channel; one it does not have is
    /// left alone.
    pub fn set_level(&mut self, channel: usize, level: f32) {
        if channel < self.channels {
            let _ = apply_declared(self, level_index(channel), RtValue::F32(level));
        }
    }

    /// Sets the pan for a specific channel; one it does not have is left
    /// alone.
    pub fn set_pan(&mut self, channel: usize, pan: f32) {
        if channel < self.channels {
            let _ = apply_declared(self, pan_index(channel), RtValue::F32(pan));
        }
    }

    /// Sets the master output level.
    pub fn set_master(&mut self, level: f32) {
        let _ = apply_declared(self, MASTER_CONTROL, RtValue::F32(level));
    }

    /// Returns the number of channels.
    pub fn channel_count(&self) -> usize {
        self.channels
    }

    /// Reads the controls once a block: a changed level, pan or master
    /// starts a glide; the first block starts at the controls' values.
    fn follow_controls(&mut self) {
        let started = self.heard > 0;
        for ch in 0..self.channels {
            follow(&mut self.levels[ch], self.level_targets[ch], started);
            follow(&mut self.pans[ch], self.pan_targets[ch], started);
        }
        follow(&mut self.master, self.master_target, started);
        self.heard = self.channels;
    }

    /// Carries on from `previous`, the mixer this one replaces in a rebuild:
    /// each channel `previous` heard starts at the level and pan it was last
    /// heard at, and the master at its master, so the first block glides
    /// from there to this mixer's controls rather than jumping to them. A
    /// channel no one heard fades in from silence at its own pan. A
    /// `previous` that never played hands nothing on.
    ///
    /// Every channel `previous` played also leaves a tail (see `tail`),
    /// which fades out from the next block unless its input is connected
    /// here before then: a channel this mixer does not have, or one whose
    /// input module the edit removed, fades rather than stopping at once.
    /// A tail `previous` was playing out carries on.
    ///
    /// Edits that install in the same block chain: a `previous` that has not
    /// played yet hands on what it took over, including channels it does not
    /// have itself, so a rebuild that drops a channel and one that restores
    /// it before the next block lose nothing. (A different type of module
    /// in the middle of such a chain hands nothing on.) Returns whether it
    /// took anything over.
    fn carry_on_from(&mut self, previous: &Mixer) -> bool {
        if previous.heard == 0 {
            return false;
        }
        for ch in 0..MAX_CHANNELS {
            if ch < previous.heard {
                self.levels[ch].snap(previous.levels[ch].value());
                self.pans[ch].snap(previous.pans[ch].value());
            } else if ch < self.channels {
                self.levels[ch].snap(UNHEARD_LEVEL);
                self.pans[ch].snap(self.pan_targets[ch]);
            }
        }
        self.master.snap(previous.master.value());
        self.heard = previous.heard;
        self.tails.carry_on_from(&previous.tails);
        if previous.tails.remembered() {
            for ch in 0..previous.channels {
                let heard = previous.tails.heard(ch);
                self.tails.depart(ch, heard, previous.heard_gains(ch));
            }
        }
        true
    }

    /// Channel `ch`'s left and right gains as last heard: its level and pan.
    fn heard_gains(&self, ch: usize) -> (f32, f32) {
        let level = self.levels[ch].value();
        let pan = self.pan_gains[ch];
        (level * pan.left, level * pan.right)
    }

    /// Mixes all inputs at frame `i`, with `tail` (see `tail`) before the
    /// master, and returns the stereo output sample.
    #[inline]
    fn mix(&mut self, i: usize, tail: (f32, f32)) -> (f32, f32) {
        let mut left = 0.0;
        let mut right = 0.0;

        for ch in 0..self.channels {
            if !self.audible[ch] {
                continue;
            }
            let level_cv = self.input_state.level_cv(ch, i);
            let level = self.levels[ch].next_value();
            let channel_out = self.input_state.audio(ch, i) * level * level_cv;
            let pan =
                (self.pans[ch].next_value() + self.input_state.pan_mod(ch, i)).clamp(-1.0, 1.0);
            let gains = self.pan_gains[ch].at(pan);
            left += channel_out * gains.left;
            right += channel_out * gains.right;
        }

        // Adding a silent tail leaves the sum as it was, bit for bit.
        left += tail.0;
        right += tail.1;

        let master_level = self.master.next_value();
        let master_cv = self.input_state.master_cv(i);
        let gain = master_level * master_cv;

        (left * gain, right * gain)
    }
}

/// Glides `ramp` to `value`, or puts it there at once before the first block.
#[inline]
fn follow(ramp: &mut LinearRamp, value: f32, started: bool) {
    if started {
        ramp.set_target(value);
    } else {
        ramp.snap(value);
    }
}

/// A channel's equal-power pan law at its last pan.
#[derive(Clone, Copy, Debug)]
struct PanGains {
    pan: f32,
    left: f32,
    right: f32,
}

impl PanGains {
    /// No pan yet: the first one works its gains out.
    const UNSET: Self = Self {
        pan: f32::NAN,
        left: 0.0,
        right: 0.0,
    };

    /// The gains at `pan`, worked out again only if it moved. A pan that is
    /// not a number equals nothing, so it is never taken from the cache.
    #[inline]
    fn at(&mut self, pan: f32) -> Self {
        if pan != self.pan {
            let angle = (pan + 1.0) * FRAC_PI_4;
            // The ends are exact: cosine of a quarter turn in `f32` is about
            // -4e-8 (-147 dB), which would leave a hard-panned channel faintly
            // audible on the far side, and negative. The sine side is already
            // exact at -1; its guard is for symmetry.
            *self = Self {
                pan,
                left: if pan >= 1.0 { 0.0 } else { angle.cos() },
                right: if pan <= -1.0 { 0.0 } else { angle.sin() },
            };
        }
        *self
    }
}

impl Module for Mixer {
    fn name(&self) -> &str {
        "Mixer"
    }

    fn process(&mut self, frames: usize) -> bool {
        self.follow_controls();
        self.mark_audible(frames);
        self.tails.start_block();
        if self.tails.playing() {
            for i in 0..frames {
                let tail = self.tails.next_frame();
                let (left, right) = self.mix(i, tail);
                self.outputs.set(i, [left, right]);
            }
        } else {
            for i in 0..frames {
                let (left, right) = self.mix(i, (0.0, 0.0));
                self.outputs.set(i, [left, right]);
            }
        }
        let inputs = &self.input_state;
        self.tails.remember(self.channels, frames, |ch, i| {
            inputs.audio(ch, i) * inputs.level_cv(ch, i)
        });
        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn silent_while(&self, _output: usize) -> Option<crate::Ports> {
        self.rest_silent_while()
    }

    fn inputs(&self) -> &[&str] {
        self.input_state.names()
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.input_state.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.input_state.set(port, value)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(&OUTPUTS, port)
    }

    /// An audio input that loses its connection leaves a tail (see
    /// `tail`), or brings back the one a rebuild left it that its
    /// connection covered; one connected before the next block keeps being
    /// heard.
    fn set_input_connected(&mut self, index: usize, connected: bool) {
        if index < self.channels {
            if connected {
                self.tails.cover(index);
            } else if self.input_state.audio_connected(index)
                && !self.tails.uncover(index)
                && self.tails.remembered()
            {
                let heard = self.tails.heard(index);
                self.tails.depart(index, heard, self.heard_gains(index));
            }
        }
        self.input_state.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        let n = self.channels;
        if index < n {
            // A channel's audio leaves through its own tail.
            None
        } else if index < 2 * n || index == 3 * n {
            // Unpatched level CV holds the level at unity.
            Some(1.0)
        } else {
            Some(0.0)
        }
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }

    fn inherit(&mut self, previous: &dyn Module) -> bool {
        previous
            .as_any()
            .and_then(|any| any.downcast_ref::<Mixer>())
            .is_some_and(|previous| self.carry_on_from(previous))
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    /// Holds a level, pan or master clamped to its range; the next block
    /// glides to it. A channel the mixer does not have takes nothing, and
    /// the channel count is its config's.
    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let RtValue::F32(value) = value else {
            return Err(Refusal::Invalid);
        };
        let held = match (control, controls::channel(control)) {
            (MASTER_CONTROL, _) => {
                self.master_target = value.clamp(0.0, MAX_LEVEL);
                self.master_target
            }
            (_, Some(Channel::Level(ch))) if ch < self.channels => {
                self.level_targets[ch] = value.clamp(0.0, MAX_LEVEL);
                self.level_targets[ch]
            }
            (_, Some(Channel::Pan(ch))) if ch < self.channels => {
                self.pan_targets[ch] = value.clamp(-1.0, 1.0);
                self.pan_targets[ch]
            }
            (_, Some(_)) => return Err(Refusal::Invalid),
            _ => return Err(Refusal::Unsupported),
        };
        Ok(RtValue::F32(held))
    }

    fn controls(&self) -> Vec<ControlMeta> {
        local_controls(self)
    }

    fn get_control(&self, key: &str) -> Result<f32, String> {
        local_get(self, key)
    }

    fn set_control(&mut self, key: &str, value: f32) -> Result<(), String> {
        local_set(self, key, value)
    }
}

#[cfg(test)]
mod pan_tests;
#[cfg(test)]
mod rebuild_tests;
#[cfg(test)]
mod tail_tests;
#[cfg(test)]
mod tests;
