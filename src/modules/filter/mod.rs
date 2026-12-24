//! Filter module for subtractive synthesis.
//!
//! The filter removes or emphasizes frequencies from the input signal,
//! which is the core of subtractive synthesis. Combined with envelope
//! modulation, filters create the classic "analog synth" sound.
//!
//! # Filter Types
//!
//! - **Low-pass (LPF)** - Removes frequencies above cutoff, warm/dark sound
//! - **High-pass (HPF)** - Removes frequencies below cutoff, thin/bright sound
//! - **Band-pass (BPF)** - Passes frequencies around cutoff, vocal/nasal sound
//! - **Bell** - Boosts or cuts `boost` dB around the cutoff, `q` wide
//! - **Low shelf / high shelf** - Boost or cut everything below / above it
//! - **Notch** - Removes the cutoff, `q` wide
//!
//! The EQ responses (bell, shelves, notch) follow the RBJ cookbook's
//! magnitudes and ignore `resonance`; lowpass, highpass and bandpass ignore
//! `boost` and `q`, and can run at 12 or 24 dB per octave (`slope`). Any
//! response can be bypassed, crossfading to the input, and a change of
//! `filter_type` crossfades from the old response to the new.
//!
//! # Features
//!
//! - Cutoff frequency: 20 Hz to 20 kHz
//! - Resonance (Q): 0.0 to 1.0 (self-oscillates near 1.0)
//! - CV inputs for cutoff and resonance modulation
//! - State-variable filter design for stability and musicality
//!
//! # Example Invention
//!
//! ```json
//! {
//!   "modules": [
//!     { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } },
//!     { "id": "filter", "type": "filter", "config": { "filter_type": "lowpass", "cutoff": 1000.0, "resonance": 0.5 } },
//!     { "id": "env", "type": "adsr", "config": { "attack": 0.01, "decay": 0.3, "sustain": 0.2, "release": 0.5 } }
//!   ],
//!   "connections": [
//!     { "from": "osc", "from_port": "audio", "to": "filter", "to_port": "audio" },
//!     { "from": "env", "from_port": "envelope", "to": "filter", "to_port": "cutoff_mod" }
//!   ]
//! }
//! ```

use std::sync::Arc;

use crate::control_request::{
    apply_held, ControlCells, ControlIndex, ControlTable, Refusal, RtValue,
};
use crate::modules::ports::{InputPorts, OutputPorts};
use crate::Module;

use self::controls::{
    BOOST, BYPASS, CUTOFF, CUTOFF_MOD_DEPTH, DEFAULT_Q, FILTER_TYPE, MAX_BOOST, MAX_Q, MIN_Q, Q,
    RESONANCE, SLOPE, TABLE,
};
use self::fade::Crossfade;
use self::response::{Classic, Frame, Response, SECOND_STAGE_DAMPING};
use self::shape::{classic_prewarp, Coefficients};

mod controls;
mod factory;
mod fade;
mod glide;
mod response;
mod rest;
mod shape;
mod types;

pub use self::factory::FilterFactory;
pub use self::fade::FADE_MS;
pub use self::glide::GLIDE_MS;
pub use self::types::FilterType;

/// Input port names, in `input_block_mut` order.
const INPUTS: [&str; 4] = ["audio", "cutoff", "cutoff_mod", "resonance"];
const AUDIO_IN: usize = 0;
const CUTOFF_IN: usize = 1;
const CUTOFF_MOD_IN: usize = 2;
const RESONANCE_IN: usize = 3;

/// Output port names, in `output_block` order.
const OUTPUTS: [&str; 1] = ["audio"];

/// A resonant filter for subtractive synthesis, and the bands of an EQ.
///
/// Uses a state-variable filter (SVF) topology, which provides excellent
/// stability and can produce low-pass, high-pass, and band-pass outputs
/// simultaneously; the EQ responses mix those taps with the input.
///
/// # Inputs
///
/// - `audio` - Audio signal to filter
/// - `cutoff` - Cutoff frequency in Hz (overrides control if connected)
/// - `cutoff_mod` - Cutoff modulation (scaled by cutoff_mod_depth, in Hz)
/// - `resonance` - Resonance modulation (0.0 to 1.0)
///
/// # Outputs
///
/// - `audio` - Filtered audio signal
///
/// # Controls
///
/// - `cutoff` - Base cutoff frequency in Hz (default: 1000.0)
/// - `resonance` - Resonance/Q 0.0-1.0 (default: 0.0)
/// - `filter_type` - lowpass, highpass, bandpass, bell, lowshelf, highshelf
///   or notch
/// - `cutoff_mod_depth` - CV modulation depth in Hz (default: 5000.0)
/// - `boost` - EQ gain in dB, -24 to 24 (default: 0)
/// - `q` - EQ width or steepness, 0.1 to 18 (default: 0.7071)
/// - `bypass` - pass the input through (default: false)
/// - `slope` - 12 or 24 dB per octave for lowpass, highpass and bandpass.
///   The 24 dB slope adds a second Butterworth stage that is 3 dB down at
///   the cutoff, so a lowpass or highpass corner sits at -6 dB rather than
///   -3 dB (resonance still peaks only in the first stage); a bandpass
///   keeps unity gain at its centre
pub struct Filter {
    sample_rate: u32,

    // Controls, applied on the thread running the filter.
    cutoff: f32,
    resonance: f32,
    filter_type: FilterType,
    cutoff_mod_depth: f32,
    boost: f32,
    q: f32,
    cells: Arc<ControlCells>,
    // Where cutoff, resonance, boost and q writes are on their way.
    glide: glide::ControlGlide,
    // How much of the filtered signal is heard (bypass).
    engaged: Crossfade,

    // The response playing, the one it replaced (heard while `type_fade`
    // moves from it to `playing`), and how far that has got.
    playing: Response,
    outgoing: Response,
    type_fade: Crossfade,

    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<{ OUTPUTS.len() }>,

    // Cached lowpass/highpass/bandpass coefficients, recomputed only when
    // the effective cutoff or resonance changes. Sentinel -1.0 forces
    // computation on first call.
    coeff_cutoff: f32,
    coeff_resonance: f32,
    classic: Classic,
}

impl Filter {
    /// Creates a new filter with default controls.
    pub fn new(sample_rate: u32) -> Self {
        Self::with_cells(
            sample_rate,
            Arc::new(ControlCells::new(controls::defaults())),
        )
    }

    /// A filter holding what `cells` hold, applied (so clamped).
    fn with_cells(sample_rate: u32, cells: Arc<ControlCells>) -> Self {
        let mut filter = Self {
            sample_rate,
            cutoff: 1000.0,
            resonance: 0.0,
            filter_type: FilterType::LowPass,
            cutoff_mod_depth: 5000.0,
            boost: 0.0,
            q: DEFAULT_Q,
            cells,
            glide: glide::ControlGlide::new(sample_rate, 1000.0, 0.0),
            engaged: Crossfade::new(sample_rate, true),
            playing: Response::new(sample_rate),
            outgoing: Response::new(sample_rate),
            type_fade: Crossfade::new(sample_rate, true),
            inputs: InputPorts::new(),
            outputs: OutputPorts::new([0.0; OUTPUTS.len()]),
            coeff_cutoff: -1.0,
            coeff_resonance: -1.0,
            classic: Classic::default(),
        };
        apply_held(&mut filter, &[]);
        filter
    }

    /// Redesigns the lowpass, highpass and bandpass coefficients, only
    /// when the effective cutoff or resonance moved. During ADSR sustain or
    /// slow LFO phases they hold still and the prewarp is skipped.
    #[inline(always)]
    fn design_classic(&mut self, cutoff: f32, resonance: f32, steep: bool) {
        if cutoff == self.coeff_cutoff && resonance == self.coeff_resonance {
            return;
        }
        let g = classic_prewarp(cutoff, self.sample_rate as f32);
        let k = 2.0 * (1.0 - resonance);
        self.classic.first = Coefficients::stage(g, k);
        if steep {
            self.classic.second = Coefficients::stage(g, SECOND_STAGE_DAMPING);
        }
        self.coeff_cutoff = cutoff;
        self.coeff_resonance = resonance;
    }

    /// Starts playing the `filter_type` last written, fading from the
    /// response playing now once the filter has been heard (at once before).
    fn switch_response(&mut self) {
        let heard = self.glide.is_heard();
        self.outgoing = self.playing;
        let playing = &mut self.playing;
        if playing.filter_type.is_eq() && !self.filter_type.is_eq() && playing.steep.is_live() {
            // The second stage stood still while an EQ response played:
            // start it from rest, and fade it back in rather than expose the
            // cold stage at once.
            playing.second_stage.reset();
            playing.steep.fade_in_again(heard);
        }
        playing.filter_type = self.filter_type;
        self.type_fade.fade_in_again(heard);
    }

    /// Crossfades the block's output towards its input as the filter is
    /// bypassed: untouched while engaged, the input itself once bypassed.
    fn apply_bypass(&mut self, frames: usize) {
        if !self.engaged.is_fading() && self.engaged.is_on() {
            return;
        }
        for i in 0..frames {
            let (dry, wet) = (self.inputs.at(AUDIO_IN, i), self.outputs.block(0)[i]);
            self.outputs.set(i, [self.engaged.mix(dry, wet)]);
        }
    }

    /// Resets the filter state.
    pub fn reset(&mut self) {
        self.playing.reset();
        self.outgoing.reset();
    }
}

impl Module for Filter {
    fn name(&self) -> &str {
        "Filter"
    }

    fn process(&mut self, frames: usize) -> bool {
        // Cutoff and resonance controls hold still except while a write
        // glides in (see `glide`). Cutoff, cutoff CV, and resonance signal
        // inputs remain audio-rate, and feedback groups call process(1).
        let cutoff_connected = self.inputs.connected(CUTOFF_IN);
        let resonance_connected = self.inputs.connected(RESONANCE_IN);
        let cutoff_mod_depth = self.cutoff_mod_depth;
        // A switch made while another is fading waits for it to finish.
        if self.playing.filter_type != self.filter_type && !self.type_fade.is_fading() {
            self.switch_response();
        }
        let fading = self.type_fade.is_fading();
        let (new, old) = (self.playing.filter_type, self.outgoing.filter_type);
        let any_eq = new.is_eq() || (fading && old.is_eq());
        let any_classic = !new.is_eq() || (fading && !old.is_eq());
        let steep = self.playing.steep.is_live() || (fading && self.outgoing.steep.is_live());

        for i in 0..frames {
            let cutoff = self.glide.next_cutoff(self.cutoff);
            let cutoff = if cutoff_connected {
                self.inputs.at(CUTOFF_IN, i).clamp(20.0, 20000.0)
            } else {
                cutoff
            };
            let modulation = self.inputs.at(CUTOFF_MOD_IN, i) * cutoff_mod_depth;
            let cutoff = (cutoff + modulation).clamp(20.0, 20000.0);
            let (boost, q) = if any_eq {
                (self.glide.next_boost(self.boost), self.glide.next_q(self.q))
            } else {
                (0.0, 0.0)
            };
            if any_classic {
                let resonance = self.glide.next_resonance(self.resonance);
                let resonance = if resonance_connected {
                    self.inputs.at(RESONANCE_IN, i)
                } else {
                    resonance
                };
                self.design_classic(cutoff, resonance.clamp(0.0, 0.99), steep);
            }
            let frame = Frame {
                input: self.inputs.at(AUDIO_IN, i),
                cutoff,
                boost,
                q,
            };
            let mut audio = self.playing.sample(&frame, &self.classic);
            if fading {
                let old = self.outgoing.sample(&frame, &self.classic);
                audio = self.type_fade.mix(old, audio);
            }
            self.outputs.set(i, [audio]);
        }
        self.apply_bypass(frames);
        if frames > 0 {
            self.glide.heard();
        }
        true
    }

    fn skip(&self, inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip(inputs)
    }

    fn inputs(&self) -> &[&str] {
        &INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.inputs.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.inputs.set(&INPUTS, port, value)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(&OUTPUTS, port)
    }

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // Unpatched, `cutoff` and `resonance` give way to their controls.
        Some(match index {
            CUTOFF_IN => self.cutoff,
            RESONANCE_IN => self.resonance,
            _ => 0.0,
        })
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let applied = match (control, value) {
            (CUTOFF, RtValue::F32(cutoff)) => {
                self.cutoff = cutoff.clamp(20.0, 20000.0);
                self.glide.cutoff_to(self.cutoff);
                RtValue::F32(self.cutoff)
            }
            (RESONANCE, RtValue::F32(resonance)) => {
                self.resonance = resonance.clamp(0.0, 1.0);
                self.glide.resonance_to(self.resonance);
                RtValue::F32(self.resonance)
            }
            (FILTER_TYPE, RtValue::U32(position)) => {
                // Played from the next block (see `switch_response`).
                self.filter_type = FilterType::from_position(position).ok_or(Refusal::Invalid)?;
                value
            }
            (CUTOFF_MOD_DEPTH, RtValue::F32(depth)) => {
                self.cutoff_mod_depth = depth.max(0.0);
                RtValue::F32(self.cutoff_mod_depth)
            }
            (BOOST, RtValue::F32(boost)) => {
                self.boost = boost.clamp(-MAX_BOOST, MAX_BOOST);
                self.glide.boost_to(self.boost);
                RtValue::F32(self.boost)
            }
            (Q, RtValue::F32(q)) => {
                self.q = q.clamp(MIN_Q, MAX_Q);
                self.glide.q_to(self.q);
                RtValue::F32(self.q)
            }
            (BYPASS, RtValue::Bool(bypass)) => {
                self.engaged.switch(!bypass, self.glide.is_heard());
                value
            }
            (SLOPE, RtValue::U32(position)) => {
                let steep = match position {
                    0 => false,
                    1 => true,
                    _ => return Err(Refusal::Invalid),
                };
                let playing = &mut self.playing;
                if steep && !playing.steep.is_live() {
                    // Starts from rest rather than from long-stale state,
                    // with its coefficients designed on the next frame.
                    playing.second_stage.reset();
                    self.coeff_cutoff = -1.0;
                }
                playing.steep.switch(steep, self.glide.is_heard());
                value
            }
            _ => return Err(Refusal::Unsupported),
        };
        Ok(applied)
    }
}

#[cfg(test)]
mod eq_tests;
#[cfg(test)]
mod glide_tests;
#[cfg(test)]
mod response_tests;
#[cfg(test)]
mod tests;
