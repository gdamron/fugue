//! Cell sequencer module for pattern-bank playback.
//!
//! The cell sequencer extends the deterministic step sequencer with multiple
//! stored cells and controls for selecting or advancing between them.
//!
//! # Dynamics
//!
//! The `velocity` output carries the velocity of the grace sounding, or else
//! of the latest note struck: its step's `velocity`, or 1.0 when it has none.
//! Held steps, rests and releases keep it. Patch it into a voice's level or
//! brightness (a VCA's `level`, say) to realize the score's dynamic marks.
//!
//! # Grace notes
//!
//! A step's `grace` chain is played as short attacks of its own, each with a
//! release before the next so that envelopes and voice allocators (`divisi`)
//! see them all. A chain takes at most half a step, its graces shrinking to
//! fit. With `grace_placement` at `before` it takes the end of the previous
//! step and the note lands on the beat; at `on_beat` it starts on the beat
//! and delays the note, as it also does where there is no previous step in
//! the cell. A clock edge that comes early cuts the chain short.
//!
//! # Held steps
//!
//! A note and the held steps after it are one unbroken gate. If the clock
//! stops, the gate releases two measured steps after the last edge, plus
//! two samples; a held edge later than that (a slowdown past half) finds
//! it released and re-attacks the note. See `docs/musical-time.md`.
//!
//! # Playback modes
//!
//! The `mode` control selects `loop` (default: the active cell repeats until
//! a command switches cells) or `one_shot`: at each cycle end the sequencer
//! auto-advances to the next cell, playing the bank through once as a single
//! long sequence; after the final cell's last step completes it falls silent
//! and latches the `ended` output gate high (exactly one rising edge). Explicit
//! cell commands (`select_cell`, `next_cell`/`previous_cell`) still work in
//! one_shot and take priority over the auto-advance; `reset` or selecting a
//! cell re-arms a finished sequencer.
//!
//! # Selecting a cell
//!
//! A `select_cell` write is a request: the control reads back the cell
//! last asked for, and the sequencer never writes it. The `cell` control
//! (telemetry) reports the cell playing, which moves as a deferred
//! selection lands at a cycle end or one-shot playback advances. Every
//! selection is acted on as it applies: one naming a cell other than the
//! one the sequencer is headed for (the cell waiting to start, or else the
//! cell playing) switches to it, at once or at the cycle end. A request
//! past the bank's end plays its last cell: it is clamped against the bank
//! as it is acted on, so a selection written with a new bank finds it.

use serde_json::Value;
use std::sync::Arc;

use crate::control_request::{
    apply_declared, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue,
};
use crate::payload::{Payload, Retired, Shared};
use crate::traits::ControlMeta;
use crate::Module;

use super::ports::{InputPorts, OutputPorts};
pub(crate) use super::step_sequencer::grace::{
    DEFAULT_GRACE_DURATION, DEFAULT_GRACE_VELOCITY, MAX_GRACE_DURATION, MIN_GRACE_DURATION,
};
use super::step_sequencer::voice::{rises, StepCue, StepVoice};
use super::step_sequencer::{parse_pattern, Step, StepError};

pub use self::factory::CellSequencerFactory;
use self::table::{
    Bank, CELL, CELLS, CELL_COUNT, ENDED, FOLLOW_CELL_LENGTH, GATE_LENGTH, GRACE_DURATION,
    GRACE_PLACEMENT, GRACE_VELOCITY, LOOP_COUNT, MODE, NEXT_CELL, ROOT_NOTE, SELECT_CELL,
    STEP_COUNT, TABLE, WAIT_FOR_CYCLE_END,
};

mod apply;
mod factory;
mod parse;
mod part;
mod playback;
mod selection;
mod table;

pub(crate) use parse::parse_sequence_bank_json;
use parse::{normalize_sequence_index, parse_sequence_bank};

const INPUTS: [&str; 6] = [
    "clock",
    "reset",
    "next_cell",
    "previous_cell",
    "select_cell",
    "wait_for_cycle_end",
];
const CLOCK_IN: usize = 0;
const RESET_IN: usize = 1;
const NEXT_CELL_IN: usize = 2;
const PREVIOUS_CELL_IN: usize = 3;
const SELECT_CELL_IN: usize = 4;
const WAIT_FOR_CYCLE_END_IN: usize = 5;
const OUTPUTS: [&str; 6] = ["frequency", "gate", "velocity", "step", "cell", "ended"];

/// Default number of steps in a cycle.
pub const DEFAULT_STEPS: usize = 16;
/// Default gate length as a ratio of step duration (0.0-1.0).
pub const DEFAULT_GATE_LENGTH: f32 = 0.5;
/// Default base MIDI note (C3).
pub const DEFAULT_ROOT_NOTE: u8 = 48;
/// The most cells a bank holds.
pub const MAX_SEQUENCES: usize = 64;
/// Upper bound on steps per cell. This sanity-bounds `cells` input (a bank
/// is built on a control thread and handed over whole), not playback cost —
/// playback is O(1) per sample regardless of length. 1024 lets a full
/// through-composed lane live in a single cell.
pub const MAX_STEPS: usize = 1024;

/// Plays one cell of a bank at a time, a step per clock gate, and moves
/// between cells on request or, in one-shot playback, on its own.
///
/// # Inputs
///
/// - `clock` - A rising edge plays the next step
/// - `reset` - A rising edge silences the note, returns to step 0 and re-arms
///   one-shot playback; the next clock edge advances from step 0
/// - `next_cell`, `previous_cell` - A rising edge selects the next or the
///   previous cell, wrapping around the bank
/// - `select_cell` - The cell to play, rounded; while connected it owns the
///   selection
/// - `wait_for_cycle_end` - Above 0.5, a selection waits for the cycle's end;
///   while connected it replaces the control
///
/// # Outputs
///
/// - `frequency` - Pitch in Hz (0.0 during a rest)
/// - `gate` - High while a note sounds
/// - `velocity` - Velocity of the grace sounding, or else of the latest note
/// - `step` - Current step, from 0
/// - `cell` - Cell playing, from 0
/// - `ended` - Latches to 1.0 when a one-shot bank has played through
pub struct CellSequencer {
    step_count: usize,
    follow_cell_length: bool,
    gate_length: f32,
    wait_for_cycle_end: bool,
    /// One-shot playback (the `mode` control: loop | one_shot).
    one_shot: bool,
    loop_count: u32,
    cells: Arc<ControlCells>,
    /// The bank, kept whole: a written one arrives as a payload, and the one
    /// it replaces is retired off the audio thread.
    sequences: Shared<Bank>,
    /// The cell the sequencer is headed for: the deferred one while a
    /// selection waits for the cycle end, otherwise the one playing. Cell
    /// commands move relative to it, and a selection of it is already met.
    selected: usize,
    /// A `select_cell` request applied since the last sample, acted on at
    /// the next one.
    requested: Option<usize>,
    /// The `next_cell` triggers applied since the last sample: each is an
    /// event of its own, so two at one sample advance two cells.
    next_requested: u32,
    current_sequence: usize,
    pending_sequence: Option<usize>,
    current_step: usize,
    /// One-shot playback of the bank has completed; `ended` latches high and
    /// clock edges are ignored until reset or an explicit cell selection.
    finished: bool,
    voice: StepVoice,
    last_gate_in: f32,
    last_reset_in: f32,
    last_next_cell_in: f32,
    last_previous_cell_in: f32,
    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
}

impl CellSequencer {
    /// Creates a sequencer with default settings and no cells.
    pub fn new(sample_rate: u32) -> Self {
        let cells = Arc::new(ControlCells::new(table::defaults()));
        Self::with_parts(sample_rate, cells, Shared::new(Vec::new()), 0)
    }

    /// A cell sequencer holding what `cells` hold, applied (so clamped),
    /// playing `bank` from cell `start_cell`.
    fn with_parts(
        sample_rate: u32,
        cells: Arc<ControlCells>,
        bank: Shared<Bank>,
        start_cell: usize,
    ) -> Self {
        let current_sequence = normalize_sequence_index(start_cell, bank.len());
        let mut seq = Self {
            step_count: DEFAULT_STEPS,
            follow_cell_length: false,
            gate_length: DEFAULT_GATE_LENGTH,
            wait_for_cycle_end: false,
            one_shot: false,
            loop_count: 0,
            cells,
            sequences: bank,
            selected: current_sequence,
            requested: None,
            next_requested: 0,
            current_sequence,
            pending_sequence: None,
            current_step: 0,
            finished: false,
            voice: StepVoice::new(sample_rate),
            last_gate_in: 0.0,
            last_reset_in: 0.0,
            last_next_cell_in: 0.0,
            last_previous_cell_in: 0.0,
            inputs: InputPorts::new(&INPUTS),
            outputs: OutputPorts::new(&OUTPUTS, [0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
        };
        // The parameters the cells hold. The selection is the start cell,
        // not a request, and a trigger or telemetry is never replayed.
        for control in [
            ROOT_NOTE,
            STEP_COUNT,
            FOLLOW_CELL_LENGTH,
            GATE_LENGTH,
            WAIT_FOR_CYCLE_END,
            MODE,
            GRACE_DURATION,
            GRACE_VELOCITY,
            GRACE_PLACEMENT,
        ] {
            if let Some(value) = seq.cells.load(control) {
                let _ = apply_declared(&mut seq, control, value);
            }
        }
        // The start cell reads back as asked for, as a request does.
        let start = RtValue::I32(start_cell.min(MAX_SEQUENCES - 1) as i32);
        seq.cells.publish(SELECT_CELL, start);
        seq.set_cell(current_sequence);
        seq.cells
            .publish(CELL_COUNT, RtValue::I32(seq.sequences.len() as i32));
        seq
    }

    fn set(&mut self, control: ControlIndex, value: RtValue) {
        let _ = apply_declared(self, control, value);
    }

    /// Sets the MIDI note the steps' offsets count from.
    pub fn with_root_note(mut self, root_note: u8) -> Self {
        self.set(ROOT_NOTE, RtValue::I32(i32::from(root_note)));
        self
    }

    /// Sets how many steps a cycle has, up to [`MAX_STEPS`].
    pub fn with_step_count(mut self, step_count: usize) -> Self {
        let step_count = step_count.min(MAX_STEPS) as i32;
        self.set(STEP_COUNT, RtValue::I32(step_count));
        self
    }

    /// Makes a cycle as long as the cell playing, rather than `step_count`.
    pub fn with_follow_cell_length(mut self, follow_cell_length: bool) -> Self {
        self.set(FOLLOW_CELL_LENGTH, RtValue::Bool(follow_cell_length));
        self
    }

    /// Sets the gate length of steps that set none.
    pub fn with_gate_length(mut self, gate_length: f32) -> Self {
        self.set(GATE_LENGTH, RtValue::F32(gate_length));
        self
    }

    /// Requests `selected_cell`, as a `select_cell` write does: the next
    /// sample switches to it (at the cycle end, when waiting for one).
    pub fn with_selected_cell(mut self, selected_cell: usize) -> Self {
        let cell = selected_cell.min(MAX_SEQUENCES - 1) as i32;
        self.set(SELECT_CELL, RtValue::I32(cell));
        self
    }

    /// Makes cell changes wait for the cycle's end.
    pub fn with_wait_for_cycle_end(mut self, wait_for_cycle_end: bool) -> Self {
        self.set(WAIT_FOR_CYCLE_END, RtValue::Bool(wait_for_cycle_end));
        self
    }

    /// Replaces the bank. Allocates, and frees the one it replaces: never
    /// call it on the audio thread.
    pub fn with_cells(mut self, cells: Vec<Vec<Step>>) -> Self {
        drop(self.adopt_bank(Shared::new(cells)));
        self
    }

    /// Enables or disables one-shot playback (the `mode` control).
    pub fn with_one_shot(mut self, one_shot: bool) -> Self {
        self.set(MODE, RtValue::U32(u32::from(one_shot)));
        self
    }

    /// Plays grace chains on the beat (`true`) or before it.
    pub fn with_grace_on_beat(mut self, on_beat: bool) -> Self {
        self.set(GRACE_PLACEMENT, RtValue::U32(u32::from(on_beat)));
        self
    }

    /// Returns the current step index.
    pub fn current_step(&self) -> usize {
        self.current_step
    }

    /// Returns the index of the cell playing.
    pub fn current_cell(&self) -> usize {
        self.current_sequence
    }
}

impl Module for CellSequencer {
    fn name(&self) -> &str {
        "CellSequencer"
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
        &INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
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

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // `select_cell` and `wait_for_cycle_end` select rather than set.
        (index != SELECT_CELL_IN && index != WAIT_FOR_CYCLE_END_IN).then_some(0.0)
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
        self.apply_control(control, value)
    }

    #[allow(private_interfaces)]
    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        self.apply_bank(control, payload)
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
mod config_tests;
#[cfg(test)]
mod grace_tests;
#[cfg(test)]
mod one_shot_tests;
#[cfg(test)]
mod request_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod tests;
