//! Struck string: one felt hammer and the one to three strings of a note it
//! strikes together, their shared bridge and their damper. One voice, made
//! to be wired into instruments: voices come from a development's
//! `voice_count`, the pedal from a `sustain` module, a body from what is
//! wired after it.
//!
//! Two kinds of setting. What the hammer and the stringing are
//! (`velocity`, `hardness`, `weight`, `position`, `stiffness`,
//! `string_count`, `detune`) is read at each strike, and a ringing note
//! keeps what it was struck with. How the strings lose energy (`decay`,
//! `brightness`, `mute`, `release`, `level`) moves while they ring.

use std::f32::consts::TAU;
use std::sync::Arc;

use crate::control_request::{
    apply_held, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue,
};
use crate::dsp::physical::{Losses, Stringing, Unison, MAX_STRINGS};
use crate::dsp::{DcBlocker, LinearRamp};
use crate::factory::{apply_control_keys, GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::ConfigKey;
use crate::modules::mixer::gain_ramp_frames;
use crate::traits::ControlMeta;
use crate::{FeedbackCut, Module, MAX_BLOCK};

use self::controls::{HIGHEST_HZ, LOWEST_HZ, TABLE};
use self::quiet::MOST_BACK;

mod controls;
#[cfg(test)]
mod edge_tests;
mod live;
mod play;
mod quiet;
mod rest;
mod strike;
#[cfg(test)]
mod tests;
mod voicing;

const TYPE_ID: &str = "struck_string";

/// Input port names, in `input_block_mut` order.
const INPUTS: [&str; 9] = [
    "frequency",
    "gate",
    "velocity",
    "hardness",
    "weight",
    "position",
    "stiffness",
    "detune",
    "bridge",
];
const FREQUENCY_IN: usize = 0;
const GATE_IN: usize = 1;
const VELOCITY_IN: usize = 2;
const HARDNESS_IN: usize = 3;
const WEIGHT_IN: usize = 4;
const POSITION_IN: usize = 5;
const STIFFNESS_IN: usize = 6;
const DETUNE_IN: usize = 7;
const BRIDGE_IN: usize = 8;

/// Output port names, in `output_block` order.
const OUTPUTS: [&str; 2] = ["audio", "impact"];

/// What the strings' motion at the bridge, in m/s, is as `audio` at
/// `level` 1; the hammer's force, in newtons, as `impact`.
const OUTPUT: f32 = 0.16;
const IMPACT: f32 = 0.005;

/// The fewest frames anything moving the bridge takes to reach the
/// hammer, as a share of the shortest period: the strings' loop cut.
const BACK_SHARE: f32 = 0.3;

/// Where `audio` is cut below: low enough to leave the lowest note whole.
const OUT_CUTOFF_HZ: f32 = 5.0;

/// Factory for constructing struck strings from configuration.
pub struct StruckStringFactory;

impl ModuleFactory for StruckStringFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        &[]
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let cells = Arc::new(ControlCells::new(controls::defaults()));
        let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
        // Every config key is a control's starting value; the registry
        // refuses any other key.
        apply_control_keys(&surface, config, |key| TABLE.resolve(key).is_some())?;
        let module = StruckString::with_cells(sample_rate, cells);
        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(module)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}

/// One felt hammer and the strings of one note.
///
/// # Inputs
/// - `frequency`: pitch in Hz the next strike takes; overrides the control
/// - `gate`: each rise strikes; while low the damper rests on the strings
/// - `velocity`: how hard the strike is, read at it; at or below 0, or
///   not finite, the control's is used
/// - `hardness`, `weight`, `position`, `stiffness`, `detune`: override
///   their controls, read at the strike
/// - `bridge`: motion arriving at the bridge from outside, in the units of
///   `audio` at `level` 1, added to the bridge's own: another sound sets
///   the strings ringing in sympathy
///
/// # Outputs
/// - `audio`: what the strings bring the bridge
/// - `impact`: the hammer's force on the strings, never negative
///
/// # Controls
/// - `frequency`, `velocity`, `hardness`, `weight`, `position`,
///   `stiffness`, `string_count`, `detune`: the strike and its strings,
///   read at each strike
/// - `decay`, `brightness`, `mute`, `release`: how the strings lose their
///   sound; a write glides over 10 ms, a ringing note's too
/// - `level`: output level, 0 to 1
pub struct StruckString {
    sample_rate: f32,
    cells: Arc<ControlCells>,

    frequency: f32,
    velocity: f32,
    hardness: f32,
    weight: f32,
    position: f32,
    stiffness: f32,
    string_count: usize,
    detune: f32,
    decay: LinearRamp,
    brightness: LinearRamp,
    mute: LinearRamp,
    release: LinearRamp,
    level: LinearRamp,
    /// Whether a frame has been played: writes before then land at once.
    heard: bool,

    strings: Unison,
    /// What the strings are laid out for now, and its key.
    stringing: Stringing,
    key: f32,
    /// Whether the strings have been struck since the module was built:
    /// until then they take the pitch on `frequency`.
    struck: bool,
    /// The losses the strings keep now, and whether a setting they follow
    /// moved since they were worked out.
    losses: Losses,
    stale: bool,
    /// How far the damper is down on the strings, 0 (lifted, while the
    /// gate is high) to 1, and what a pass keeps once it is all the way
    /// down.
    damper: f32,
    damped: f32,
    gate_high: bool,
    /// Frames into the current live-settings tick.
    tick: usize,
    /// What the strings played before they were taken over, fading out.
    takeover: f32,
    takeover_left: f32,
    /// The last frame's sound, before the level.
    last_sound: f32,
    /// One over the number of strings.
    share: f32,
    bridge_blocker: DcBlocker,
    /// Keeps what holds the strings off centre out of `audio`.
    out_blocker: DcBlocker,
    /// The fewest frames anything at `bridge` takes to reach an output.
    back: usize,
    /// When the strings fall silent, and what they have rung.
    quiet: quiet::Quiet,
    ringing: rest::Ringing,
    /// The last frame of the last block played.
    last_frame: usize,

    inputs: [[f32; MAX_BLOCK]; INPUTS.len()],
    connected: [bool; INPUTS.len()],
    audio: [f32; MAX_BLOCK],
    impact: [f32; MAX_BLOCK],
}

impl StruckString {
    /// A struck string holding what `cells` hold, applied (so clamped).
    fn with_cells(sample_rate: u32, cells: Arc<ControlCells>) -> Self {
        let rate = sample_rate.max(1) as f32;
        let longest = (rate / LOWEST_HZ).ceil() as usize + 8;
        let back = ((BACK_SHARE * rate / HIGHEST_HZ).floor() as usize).clamp(1, MOST_BACK);
        let glide = live::glide_ticks(rate);
        let mut module = Self {
            sample_rate: rate,
            cells,
            frequency: 261.63,
            velocity: 0.6,
            hardness: 0.5,
            weight: 0.5,
            position: 0.12,
            stiffness: 0.5,
            string_count: MAX_STRINGS,
            detune: 0.5,
            decay: LinearRamp::new(0.5, glide),
            brightness: LinearRamp::new(0.5, glide),
            mute: LinearRamp::new(0.0, glide),
            release: LinearRamp::new(0.25, glide),
            level: LinearRamp::new(1.0, gain_ramp_frames(sample_rate)),
            heard: false,
            strings: Unison::new(sample_rate, longest),
            stringing: Stringing {
                pitch: TAU * 261.63 / rate,
                stiffness: 0.0,
                position: 0.12,
                count: 1,
                detune: 0.0,
                back,
            },
            key: 60.0,
            struck: false,
            losses: Losses {
                gain: [0.0; MAX_STRINGS],
                bright: 1.0,
                coupling: 0.0,
            },
            stale: true,
            damper: 1.0,
            damped: 1.0,
            gate_high: false,
            tick: 0,
            takeover: 0.0,
            takeover_left: 0.0,
            last_sound: 0.0,
            share: 1.0,
            bridge_blocker: DcBlocker::new(sample_rate),
            out_blocker: DcBlocker::with_cutoff(sample_rate, OUT_CUTOFF_HZ),
            back,
            quiet: quiet::Quiet::default(),
            ringing: rest::Ringing::default(),
            last_frame: 0,
            inputs: [[0.0; MAX_BLOCK]; INPUTS.len()],
            connected: [false; INPUTS.len()],
            audio: [0.0; MAX_BLOCK],
            impact: [0.0; MAX_BLOCK],
        };
        apply_held(&mut module, &[]);
        module.level.settle();
        module.follow_frequency(0);
        module.refresh();
        module
    }
}

impl Module for StruckString {
    fn name(&self) -> &str {
        "Struck string"
    }

    fn process(&mut self, frames: usize) -> bool {
        let frames = frames.min(MAX_BLOCK);
        self.ringing.begin();
        self.run(frames);
        self.heard_block(frames);
        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn silent_while(&self, _output: usize) -> Option<crate::Ports> {
        self.rest_silent_while()
    }

    fn advance(&mut self, frames: u64) {
        self.rest_advance(frames);
    }

    fn rings_down(&self) -> bool {
        true
    }

    fn tail(&self) -> Option<crate::Tail> {
        self.rest_tail()
    }

    fn retire(&mut self) {
        self.rest_retire();
    }

    fn feedback_cut(&self) -> Option<FeedbackCut> {
        Some(FeedbackCut {
            frames: self.back,
            absorbed: &[BRIDGE_IN],
        })
    }

    fn emit(&mut self, frames: usize) {
        let frames = frames.min(self.back).min(MAX_BLOCK);
        self.ringing.begin();
        self.emit_frames(0, frames);
    }

    fn absorb(&mut self, frames: usize) {
        let frames = frames.min(self.back).min(MAX_BLOCK);
        self.absorb_frames(0, frames);
        self.heard_block(frames);
    }

    fn inputs(&self) -> &[&str] {
        &INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.inputs[index.min(INPUTS.len() - 1)]
    }

    fn output_block(&self, index: usize) -> &[f32] {
        match index {
            0 => &self.audio,
            _ => &self.impact,
        }
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        let index = INPUTS
            .iter()
            .position(|name| *name == port)
            .ok_or_else(|| format!("Unknown input port: {port}"))?;
        self.inputs[index].fill(value);
        self.connected[index] = true;
        Ok(())
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        match port {
            "audio" => Ok(self.audio[0]),
            "impact" => Ok(self.impact[0]),
            _ => Err(format!("Unknown output port: {port}")),
        }
    }

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        if let Some(flag) = self.connected.get_mut(index) {
            *flag = connected;
        }
    }

    fn input_fades_in(&self, index: usize) -> bool {
        // Sound at the bridge comes in gently; the rest are read at a
        // strike or are a gate.
        index == BRIDGE_IN
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // An unpatched setting gives way to its control.
        Some(match index {
            FREQUENCY_IN => self.frequency,
            HARDNESS_IN => self.hardness,
            WEIGHT_IN => self.weight,
            POSITION_IN => self.position,
            STIFFNESS_IN => self.stiffness,
            DETUNE_IN => self.detune,
            _ => 0.0,
        })
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        self.apply_control(control, value)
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
