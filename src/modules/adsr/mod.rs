//! ADSR envelope generator module.

use std::sync::Arc;

use crate::control_request::{
    apply_held, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue,
};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{ConfigKey, ConfigReader};
use crate::traits::ControlMeta;
use crate::Module;

use self::controls::{ATTACK as ATTACK_CONTROL, DECAY as DECAY_CONTROL};
use self::controls::{RELEASE as RELEASE_CONTROL, SUSTAIN as SUSTAIN_CONTROL, TABLE};
use super::ports::{InputPorts, OutputPorts};

mod controls;
mod rest;

/// Factory for constructing ADSR modules from configuration.
pub struct AdsrFactory;

const TYPE_ID: &str = "adsr";
const INPUTS: [&str; 5] = ["gate", "attack", "decay", "sustain", "release"];
const OUTPUTS: [&str; 1] = ["envelope"];
const GATE_IN: usize = 0;
const ATTACK_IN: usize = 1;
const DECAY_IN: usize = 2;
const SUSTAIN_IN: usize = 3;
const RELEASE_IN: usize = 4;
const ATTACK: ConfigKey = ConfigKey::float("attack");
const DECAY: ConfigKey = ConfigKey::float("decay");
const SUSTAIN: ConfigKey = ConfigKey::float("sustain");
const RELEASE: ConfigKey = ConfigKey::float("release");

impl ModuleFactory for AdsrFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        &[ATTACK, DECAY, SUSTAIN, RELEASE]
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let attack = reader.float(&ATTACK)?.unwrap_or(0.01);
        let decay = reader.float(&DECAY)?.unwrap_or(0.1);
        let sustain = reader.float(&SUSTAIN)?.unwrap_or(0.7);
        let release = reader.float(&RELEASE)?.unwrap_or(0.2);

        let cells = Arc::new(ControlCells::new(controls::defaults()));
        cells.publish(ATTACK_CONTROL, RtValue::F32(attack));
        cells.publish(DECAY_CONTROL, RtValue::F32(decay));
        cells.publish(SUSTAIN_CONTROL, RtValue::F32(sustain));
        cells.publish(RELEASE_CONTROL, RtValue::F32(release));
        let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
        let adsr = Adsr::with_cells(sample_rate, cells);

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(adsr)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}

/// ADSR envelope generator with named ports for modular routing.
///
/// Generates classic Attack-Decay-Sustain-Release envelope curves based on
/// a gate input signal.
///
/// # Inputs
/// - `gate`: Trigger/gate signal (>0.0 = on, 0.0 = off)
/// - `attack`: Attack time in seconds (overrides control if connected)
/// - `decay`: Decay time in seconds (overrides control if connected)
/// - `sustain`: Sustain level 0.0-1.0 (overrides control if connected)
/// - `release`: Release time in seconds (overrides control if connected)
///
/// # Outputs
/// - `envelope`: Envelope value 0.0-1.0 suitable for VCA control
///
/// # Controls
/// - `attack`: Attack time in seconds (default: 0.01)
/// - `decay`: Decay time in seconds (default: 0.1)
/// - `sustain`: Sustain level 0.0-1.0 (default: 0.7)
/// - `release`: Release time in seconds (default: 0.2)
///
/// # Example
///
/// ```rust,ignore
/// // Route clock gate to ADSR, then to VCA
/// {
///   "connections": [
///     {"from": "clock", "from_port": "beat", "to": "adsr", "to_port": "gate"},
///     {"from": "adsr", "from_port": "envelope", "to": "vca", "to_port": "level"}
///   ]
/// }
/// ```
pub struct Adsr {
    sample_rate: u32,

    // Controls, applied on the thread running the envelope.
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    cells: Arc<ControlCells>,

    // Signal inputs (set each block when connected)
    inputs: InputPorts<{ INPUTS.len() }>,

    // Cached output block
    outputs: OutputPorts<1>,

    // State
    envelope_value: f32,
    last_gate_high: bool,
    phase: EnvelopePhase,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum EnvelopePhase {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

impl Adsr {
    /// Creates a new ADSR envelope generator with default controls.
    pub fn new(sample_rate: u32) -> Self {
        Self::with_cells(
            sample_rate,
            Arc::new(ControlCells::new(controls::defaults())),
        )
    }

    /// An envelope holding what `cells` hold, applied (so clamped).
    fn with_cells(sample_rate: u32, cells: Arc<ControlCells>) -> Self {
        let mut adsr = Self {
            sample_rate,
            attack: 0.0,
            decay: 0.0,
            sustain: 0.0,
            release: 0.0,
            cells,
            inputs: InputPorts::new(),
            outputs: OutputPorts::new([0.0]),
            envelope_value: 0.0,
            last_gate_high: false,
            phase: EnvelopePhase::Idle,
        };
        apply_held(&mut adsr, &[]);
        adsr
    }

    /// Computes rate of change per sample for a given time duration.
    fn rate_per_sample(&self, time_seconds: f32) -> f32 {
        if time_seconds <= 0.0 {
            return 1.0; // Instant
        }
        1.0 / (time_seconds * self.sample_rate as f32)
    }

    /// Plays frame `i`. A patched stage input stands in for its control.
    #[inline(always)]
    fn play_frame(&mut self, i: usize) {
        let gate_high = self.inputs.at(GATE_IN, i) > 0.0;
        if gate_high && !self.last_gate_high {
            self.phase = EnvelopePhase::Attack;
        } else if !gate_high && self.last_gate_high {
            self.phase = EnvelopePhase::Release;
        }
        self.last_gate_high = gate_high;

        let seconds =
            |port, control: f32| self.inputs.patched(port, i).map_or(control, |s| s.max(0.0));
        let sustain = (self.inputs.patched(SUSTAIN_IN, i))
            .map_or(self.sustain, |level| level.clamp(0.0, 1.0));
        match self.phase {
            EnvelopePhase::Idle => self.envelope_value = 0.0,
            EnvelopePhase::Attack => {
                self.envelope_value += self.rate_per_sample(seconds(ATTACK_IN, self.attack));
                if self.envelope_value >= 1.0 {
                    self.envelope_value = 1.0;
                    self.phase = EnvelopePhase::Decay;
                }
            }
            EnvelopePhase::Decay => {
                self.envelope_value -= self.rate_per_sample(seconds(DECAY_IN, self.decay));
                if self.envelope_value <= sustain {
                    self.envelope_value = sustain;
                    self.phase = EnvelopePhase::Sustain;
                }
            }
            EnvelopePhase::Sustain => self.envelope_value = sustain,
            EnvelopePhase::Release => {
                self.envelope_value -= self.rate_per_sample(seconds(RELEASE_IN, self.release));
                if self.envelope_value <= 0.0 {
                    self.envelope_value = 0.0;
                    self.phase = EnvelopePhase::Idle;
                }
            }
        }
        // A NaN sustain never ends the decay, which then falls below 0.
        self.outputs.set(i, [self.envelope_value.clamp(0.0, 1.0)]);
    }
}

impl Module for Adsr {
    fn name(&self) -> &str {
        "Adsr"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            self.play_frame(i);
        }
        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn silent_while(&self, _output: usize) -> Option<crate::Ports> {
        self.rest_silent_while()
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
        // Each unpatched stage input gives way to its control.
        Some(match index {
            ATTACK_IN => self.attack,
            DECAY_IN => self.decay,
            SUSTAIN_IN => self.sustain,
            RELEASE_IN => self.release,
            _ => 0.0,
        })
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let RtValue::F32(value) = value else {
            return Err(Refusal::Unsupported);
        };
        let field = match control {
            ATTACK_CONTROL => &mut self.attack,
            DECAY_CONTROL => &mut self.decay,
            SUSTAIN_CONTROL => {
                self.sustain = value.clamp(0.0, 1.0);
                return Ok(RtValue::F32(self.sustain));
            }
            RELEASE_CONTROL => &mut self.release,
            _ => return Err(Refusal::Unsupported),
        };
        *field = value.max(0.0);
        Ok(RtValue::F32(*field))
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
mod tests;
