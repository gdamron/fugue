//! Step sequencer module for deterministic pattern playback.
//!
//! The step sequencer plays back a fixed pattern of notes, advancing one step
//! per clock gate. Unlike the `MelodyGenerator` which uses weighted random
//! selection, the step sequencer provides deterministic, repeatable patterns.
//!
//! # Features
//!
//! - Configurable pattern length (default 16 steps)
//! - Per-step note values with base note offset
//! - Per-step gate length control
//! - Support for rests (null notes)
//! - Per-step velocity on a `velocity` output, heard only where it is
//!   connected (a voice's `velocity` input, say)
//! - Reset input for pattern restart
//! - Step output for visualization/sync
//!
//! # Example Invention
//!
//! ```json
//! {
//!   "modules": [
//!     { "id": "clock", "type": "clock", "config": { "bpm": 120.0 } },
//!     {
//!       "id": "seq",
//!       "type": "step_sequencer",
//!       "config": {
//!         "root_note": 48,
//!         "step_count": 8,
//!         "gate_length": 0.5,
//!         "pattern": [
//!           { "note": 0 },
//!           { "note": null },
//!           { "note": 7, "gate_length": 0.8 },
//!           { "note": 5 },
//!           { "note": null },
//!           { "note": 0, "gate_length": 1.0 },
//!           { "note": 2 },
//!           { "note": null }
//!         ]
//!       }
//!     },
//!     { "id": "osc", "type": "oscillator" },
//!     { "id": "vca", "type": "vca" },
//!     { "id": "dac", "type": "dac" }
//!   ],
//!   "connections": [
//!     { "from": "clock", "from_port": "beat", "to": "seq", "to_port": "clock" },
//!     { "from": "seq", "from_port": "frequency", "to": "osc", "to_port": "frequency" },
//!     { "from": "seq", "from_port": "gate", "to": "vca", "to_port": "level" },
//!     { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
//!     { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
//!   ]
//! }
//! ```

use std::sync::Arc;

use crate::control_request::{
    apply_declared, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue,
};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::payload::{Payload, Retired, Shared};
use crate::traits::ControlMeta;
use crate::Module;

use self::controls::{
    ENDED, GATE_LENGTH, GRACE_DURATION, GRACE_PLACEMENT, MAX_STEPS, MODE, PATTERN, ROOT_NOTE,
    STEP_COUNT, TABLE,
};

mod controls;
mod factory;
pub(crate) mod grace;
mod inputs;
mod outputs;
mod parse;
mod step;
pub(crate) mod voice;

pub use factory::StepSequencerFactory;
use grace::{MAX_GRACE_DURATION, MIN_GRACE_DURATION};
pub(crate) use parse::{parse_pattern, parse_step, StepError};
pub use step::{GraceChain, Step, MAX_GRACE_NOTES, STEP_KEYS};
use voice::{rises, StepCue, StepVoice};

/// Default number of steps in a pattern.
pub const DEFAULT_STEPS: usize = 16;

/// Default gate length as a ratio of step duration (0.0-1.0).
pub const DEFAULT_GATE_LENGTH: f32 = 0.5;

/// Default base MIDI note (C3).
pub const DEFAULT_ROOT_NOTE: u8 = 48;

/// A deterministic step sequencer for pattern playback.
///
/// Plays back a fixed pattern of notes, advancing one step per clock gate.
/// Supports per-step gate lengths and rests.
///
/// # Inputs
///
/// - `clock` - Clock input (rising edge advances step)
/// - `reset` - Reset input (rising edge resets to step 0 and re-arms one-shot)
///
/// # Outputs
///
/// - `frequency` - Current note frequency in Hz (0.0 during rest)
/// - `gate` - Output gate signal (high during note, low during rest)
/// - `velocity` - The latest attack's velocity: a step's `velocity` (1.0
///   when it declares none), or a grace note's. It changes on the sample
///   the gate rises and holds through the note, its release, rests and held
///   steps, so a ringing tail never sees it jump; 1.0 before any note. The
///   stored velocity is heard only where this output is connected.
/// - `step` - Current step number (0 to steps-1)
/// - `ended` - End-of-sequence gate: 0.0 while playing; latches to 1.0 when a
///   one-shot pattern completes (exactly one rising edge per playthrough) and
///   stays high until `reset` or a switch back to loop mode
///
/// # Grace notes
///
/// A step's `grace` chain plays as short separate attacks on the mono
/// frequency/gate stream ahead of the principal, each followed by a real
/// release gap so downstream envelopes retrigger. `grace_duration`
/// (seconds, default 0.06) sets each grace's length (the chain clamps to half the
/// measured step duration); `grace_placement` selects `before` (default:
/// steal the previous step's tail, principal on the grid) or `on_beat`
/// (chain starts at the edge and delays the principal). A decorated step
/// with no previous step to steal from falls back to on-beat realization;
/// a chain overrun by the next clock edge is truncated — the principal
/// always wins. Each grace sounds at 0.8 times its step's velocity, under
/// either placement; the principal at the step's own.
///
/// # Playback modes
///
/// The `mode` control selects `loop` (default; the pattern repeats forever)
/// or `one_shot`: the pattern plays once, the final step sounds for its full
/// duration, and on the next clock edge the sequencer falls silent and fires
/// `ended`. Further clock edges are ignored until `reset` re-arms it.
///
/// # Example
///
/// ```rust,ignore
/// use fugue::modules::step_sequencer::{StepSequencer, Step};
///
/// let mut seq = StepSequencer::new(44100)
///     .with_root_note(48)
///     .with_step_count(8)
///     .with_pattern(vec![
///         Step::note(0),
///         Step::rest(),
///         Step::note_with_gate(7, 0.8),
///         Step::note(5),
///     ]);
/// ```
pub struct StepSequencer {
    // Controls, applied on the thread running the sequencer.
    step_count: usize,
    gate_length: f32,
    /// One-shot playback (the `mode` control: loop | one_shot).
    one_shot: bool,
    cells: Arc<ControlCells>,
    /// The pattern, kept whole: a written one arrives as a payload, and
    /// the one it replaces is retired off the audio thread.
    pattern: Shared<Vec<Step>>,
    /// Current step index (0 to steps-1).
    current_step: usize,
    /// A reset since the last clock edge: the next edge plays step 0
    /// rather than advancing past it (the step period is still measured).
    restart: bool,
    /// One-shot playback has completed; the `ended` output latches high and
    /// clock edges are ignored until reset (or a switch back to loop mode).
    finished: bool,
    voice: StepVoice,
    /// The `velocity` output: the latest attack's velocity, latched as the
    /// gate rises.
    velocity: f32,
    /// The gate output was high on the previous sample.
    gate_was_high: bool,

    // Edge detection state
    last_gate_in: f32,
    last_reset_in: f32,

    // Input values
    inputs: inputs::StepSequencerInputs,

    // Cached outputs
    outputs: outputs::StepSequencerOutputs,
}

impl StepSequencer {
    /// Creates a new step sequencer with the given sample rate.
    pub fn new(sample_rate: u32) -> Self {
        let cells = Arc::new(ControlCells::new(controls::defaults()));
        Self::with_parts(sample_rate, cells, Shared::new(Vec::new()))
    }

    /// A step sequencer holding what `cells` hold, applied (so clamped),
    /// playing `pattern`.
    fn with_parts(sample_rate: u32, cells: Arc<ControlCells>, pattern: Shared<Vec<Step>>) -> Self {
        let mut seq = Self {
            step_count: DEFAULT_STEPS,
            gate_length: DEFAULT_GATE_LENGTH,
            one_shot: false,
            cells,
            pattern,
            current_step: 0,
            restart: false,
            finished: false,
            voice: StepVoice::new(sample_rate),
            velocity: 1.0,
            gate_was_high: false,
            last_gate_in: 0.0,
            last_reset_in: 0.0,
            inputs: inputs::StepSequencerInputs::new(),
            outputs: outputs::StepSequencerOutputs::new(),
        };
        for index in 0..TABLE.len() {
            let index = ControlIndex(index as u16);
            if let Some(value) = seq.cells.load(index) {
                let _ = apply_declared(&mut seq, index, value);
            }
        }
        seq
    }

    fn set(&mut self, control: ControlIndex, value: RtValue) {
        let _ = apply_declared(self, control, value);
    }

    /// Sets the base MIDI note.
    pub fn with_root_note(mut self, root_note: u8) -> Self {
        self.set_root_note(root_note);
        self
    }

    /// Sets the number of steps in the pattern.
    pub fn with_step_count(mut self, step_count: usize) -> Self {
        self.set_step_count(step_count);
        self
    }

    /// Sets the default gate length (ratio of step duration, 0.0-1.0).
    pub fn with_gate_length(mut self, gate_length: f32) -> Self {
        self.set_gate_length(gate_length);
        self
    }

    /// Sets the pattern.
    pub fn with_pattern(mut self, pattern: Vec<Step>) -> Self {
        self.set_pattern(pattern);
        self
    }

    /// Enables or disables one-shot playback (the `mode` control).
    pub fn with_one_shot(mut self, one_shot: bool) -> Self {
        self.set(MODE, RtValue::U32(u32::from(one_shot)));
        self
    }

    /// Sets the base MIDI note.
    pub fn set_root_note(&mut self, root_note: u8) {
        self.set(ROOT_NOTE, RtValue::I32(i32::from(root_note)));
    }

    /// Sets the number of steps.
    pub fn set_step_count(&mut self, step_count: usize) {
        let step_count = step_count.min(MAX_STEPS as usize) as i32;
        self.set(STEP_COUNT, RtValue::I32(step_count));
    }

    /// Sets the default gate length.
    pub fn set_gate_length(&mut self, gate_length: f32) {
        self.set(GATE_LENGTH, RtValue::F32(gate_length));
    }

    /// Sets the pattern. Allocates, and frees the one it replaces: never
    /// call it on the audio thread.
    pub fn set_pattern(&mut self, pattern: Vec<Step>) {
        self.pattern = Shared::new(pattern);
    }

    /// Returns the current step index.
    pub fn current_step(&self) -> usize {
        self.current_step
    }

    /// Returns the number of steps.
    pub fn step_count(&self) -> usize {
        self.step_count
    }

    /// Gets the step at the given index, returning a rest if out of bounds.
    fn get_step(&self, index: usize) -> Step {
        self.pattern.get(index).cloned().unwrap_or_default()
    }

    fn start_step(&mut self) {
        let step = self.get_step(self.current_step);
        let next_index = self.current_step + 1;
        let next = (next_index < self.step_count).then(|| self.get_step(next_index));
        // Looping wraps the look-ahead for a held step, so a held step 0
        // continues the pattern's last note, but not the one for a grace
        // chain: a decorated step 0 plays its chain on the beat.
        let bridges = match &next {
            Some(next) => next.held,
            None => !self.one_shot && self.get_step(0).held,
        };
        let gate_length = if step.held {
            1.0
        } else {
            step.gate_length.unwrap_or(self.gate_length)
        };
        self.voice.start_step(StepCue {
            step,
            gate_length,
            bridges,
            next,
            gate_was_high: self.gate_was_high,
        });
    }

    /// Resets to step 0 and re-arms one-shot playback: the next clock edge
    /// plays step 0, as the first one does.
    fn reset(&mut self) {
        self.current_step = 0;
        self.restart = true;
        self.voice.silence();
        self.set_finished(false);
    }

    /// Ends one-shot playback: silence the voice and latch the `ended` gate.
    fn finish(&mut self) {
        self.set_finished(true);
        self.voice.silence();
    }

    /// Updates `finished` and publishes it as the read-only `ended` control
    /// (an event-rate store, not per sample).
    fn set_finished(&mut self, finished: bool) {
        self.finished = finished;
        self.cells.publish(ENDED, RtValue::Bool(finished));
    }

    /// Processes one sample.
    fn process_sample(&mut self, i: usize) {
        let (clock, reset) = (self.inputs.clock(i), self.inputs.reset(i));

        // A reset takes priority over a clock edge on its sample.
        if rises(reset, self.last_reset_in) {
            self.reset();
        }

        // Leaving one_shot mode while finished re-arms playback.
        if self.finished && !self.one_shot {
            self.set_finished(false);
        }

        if rises(clock, self.last_gate_in) {
            // Edges a finished one-shot pattern ignores still keep time, so
            // a reset plays its first step at the clock's length.
            let advances = self.voice.clock_edge() && !self.restart;
            if !self.finished {
                self.restart = false;
                self.play_edge(advances);
            }
        }

        let sounding = self.voice.next_sample();
        // Velocity moves only as an attack starts: the sample the gate
        // rises, never under a sounding note or its release.
        if sounding.gate && !self.gate_was_high {
            self.velocity = sounding.velocity;
        }
        self.gate_was_high = sounding.gate;
        self.outputs.set(
            i,
            sounding.frequency,
            f32::from(sounding.gate),
            self.velocity,
            self.current_step as f32,
            f32::from(self.finished),
        );

        self.last_gate_in = clock;
        self.last_reset_in = reset;
    }

    /// Plays the step a clock edge starts: the next one when it `advances`,
    /// or the current one. In one-shot playback the edge after the last step
    /// ends the pattern instead.
    fn play_edge(&mut self, advances: bool) {
        if advances {
            if self.one_shot && self.current_step + 1 >= self.step_count {
                self.finish();
                return;
            }
            self.current_step = (self.current_step + 1) % self.step_count;
        }
        self.start_step();
    }
}

impl Module for StepSequencer {
    fn name(&self) -> &str {
        "StepSequencer"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            self.process_sample(i);
        }
        true
    }

    fn measured_clock_input(&self) -> Option<&'static str> {
        Some("clock")
    }

    fn expect_clock_step(&mut self, samples: u32) {
        self.voice.expect_step(samples);
    }

    fn inputs(&self) -> &[&str] {
        &inputs::INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &outputs::OUTPUTS
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.inputs.set(port, value)
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.inputs.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(port)
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        Ok(match (control, value) {
            (ROOT_NOTE, RtValue::I32(note)) => {
                self.voice.root_note = note.clamp(0, 127) as u8;
                RtValue::I32(i32::from(self.voice.root_note))
            }
            (STEP_COUNT, RtValue::I32(count)) => {
                self.step_count = count.clamp(1, MAX_STEPS) as usize;
                RtValue::I32(self.step_count as i32)
            }
            (GATE_LENGTH, RtValue::F32(length)) => {
                self.gate_length = length.clamp(0.0, 1.0);
                RtValue::F32(self.gate_length)
            }
            (MODE, RtValue::U32(mode @ 0..=1)) => {
                self.one_shot = mode == 1;
                value
            }
            (GRACE_DURATION, RtValue::F32(seconds)) => {
                let seconds = seconds.clamp(MIN_GRACE_DURATION, MAX_GRACE_DURATION);
                self.voice.set_grace_duration(seconds);
                RtValue::F32(seconds)
            }
            (GRACE_PLACEMENT, RtValue::U32(placement @ 0..=1)) => {
                self.voice.grace_on_beat = placement == 1;
                value
            }
            (MODE | GRACE_PLACEMENT, RtValue::U32(_)) => return Err(Refusal::Invalid),
            _ => return Err(Refusal::Unsupported),
        })
    }

    /// Takes a written pattern from the next sample: the step playing keeps
    /// sounding, and the next clock edge reads the new pattern (a rest past
    /// its end, as ever).
    #[allow(private_interfaces)]
    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        if control != PATTERN {
            return Err((Refusal::Unsupported, payload));
        }
        match payload.downcast::<Vec<Step>>() {
            Ok(pattern) => Ok(std::mem::replace(&mut self.pattern, pattern).into()),
            Err(payload) => Err((Refusal::Invalid, payload)),
        }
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
mod held_gate_tests;
#[cfg(test)]
mod pattern_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod velocity_tests;

#[cfg(test)]
mod retrigger_dip_tests {
    use super::*;

    /// Regression (mirrors the cell_sequencer test): an over-estimated
    /// first step must not swallow the retrigger of a note on step 1.
    #[test]
    fn first_step_overrun_still_retriggers_next_note() {
        let mut seq = StepSequencer::new(1000)
            .with_step_count(4)
            .with_gate_length(0.95)
            .with_pattern(vec![
                Step::note(0),
                Step::note(5),
                Step::rest(),
                Step::rest(),
            ]);

        let mut rising_edges = 0;
        let mut last_gate = 0.0;
        for sample in 0..400 {
            let clock = if sample % 100 < 50 { 1.0 } else { 0.0 };
            seq.set_input("clock", clock).unwrap();
            seq.process(1);
            let gate = seq.get_output("gate").unwrap();
            if gate > 0.5 && last_gate <= 0.5 {
                rising_edges += 1;
            }
            last_gate = gate;
        }

        assert_eq!(rising_edges, 2);
    }
}
