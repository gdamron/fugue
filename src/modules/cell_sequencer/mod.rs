//! Cell sequencer module for pattern-bank playback.
//!
//! The cell sequencer extends the deterministic step sequencer with multiple
//! stored cells and controls for selecting or advancing between them.
//!
//! # Dynamics
//!
//! The `velocity` output carries the most recently struck step's `velocity`
//! (1.0 when the step has none), updating only at note onsets — holds, rests,
//! and releases keep the struck level so a ringing tail never jumps. Patch it
//! into a voice's level/brightness (e.g. a VCA `cv`) to realize the score's
//! dynamic marks.
//!
//! # Grace notes
//!
//! A step's `grace` chain (see the score module docs) is realized as short
//! separate attacks on the same mono frequency/gate/velocity stream, each
//! followed by a real release gap so downstream envelopes and voice
//! allocators (`divisi`) see distinct rising edges. Realization is a
//! performance decision, deterministic given three controls:
//!
//! - `grace_duration` (default 0.06 s): duration of each grace. The whole
//!   chain is clamped to half the measured step duration, shrinking
//!   proportionally rather than dropping graces.
//! - `grace_velocity` (default 0.8): velocity scale relative to the
//!   decorated step's `velocity`.
//! - `grace_placement` (default `before`): `before` steals the tail of the
//!   previous step so the principal lands on the grid (acciaccatura);
//!   `on_beat` starts the chain at the step edge and delays the principal
//!   (appoggiatura-leaning). With `before`, a decorated step that has no
//!   previous step to steal from (cold start, or step 0 after a cell
//!   boundary — the look-ahead never crosses cells) falls back to on-beat
//!   realization; if the real clock edge arrives while a chain is still
//!   sounding (accelerando), the chain is truncated and the principal wins.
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
mod inputs;
mod outputs;
mod parse;
mod part;
mod table;

pub(crate) use parse::parse_sequence_bank_json;
use parse::{normalize_sequence_index, parse_sequence_bank};

pub const DEFAULT_STEPS: usize = 16;
pub const DEFAULT_GATE_LENGTH: f32 = 0.5;
pub const DEFAULT_ROOT_NOTE: u8 = 48;
pub const MAX_SEQUENCES: usize = 64;
/// Upper bound on steps per cell. This sanity-bounds `cells` input (a bank
/// is built on a control thread and handed over whole), not playback cost —
/// playback is O(1) per sample regardless of length. 1024 lets a full
/// through-composed lane live in a single cell.
pub const MAX_STEPS: usize = 1024;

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
    inputs: inputs::CellSequencerInputs,
    outputs: outputs::CellSequencerOutputs,
}

impl CellSequencer {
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
            inputs: inputs::CellSequencerInputs::new(),
            outputs: outputs::CellSequencerOutputs::new(),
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

    pub fn with_root_note(mut self, root_note: u8) -> Self {
        self.set(ROOT_NOTE, RtValue::I32(i32::from(root_note)));
        self
    }

    pub fn with_step_count(mut self, step_count: usize) -> Self {
        let step_count = step_count.min(MAX_STEPS) as i32;
        self.set(STEP_COUNT, RtValue::I32(step_count));
        self
    }

    pub fn with_follow_cell_length(mut self, follow_cell_length: bool) -> Self {
        self.set(FOLLOW_CELL_LENGTH, RtValue::Bool(follow_cell_length));
        self
    }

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

    pub fn current_step(&self) -> usize {
        self.current_step
    }

    pub fn current_cell(&self) -> usize {
        self.current_sequence
    }

    /// Takes `bank` whole, from the next sample, returning the bank it
    /// replaces for retiring. The playing and waiting cells, and the
    /// selection, are clamped into it. Allocation-, free- and lock-free.
    fn adopt_bank(&mut self, bank: Shared<Bank>) -> Shared<Bank> {
        let replaced = std::mem::replace(&mut self.sequences, bank);
        let len = self.sequences.len();
        self.cells.publish(CELL_COUNT, RtValue::I32(len as i32));

        if len == 0 {
            self.pending_sequence = None;
            self.current_step = 0;
            self.voice.silence();
            self.set_loop_count(0);
        }

        self.current_sequence = normalize_sequence_index(self.current_sequence, len);
        self.pending_sequence = self
            .pending_sequence
            .map(|index| normalize_sequence_index(index, len));
        self.selected = normalize_sequence_index(self.selected, len);
        self.set_cell(self.current_sequence);
        replaced
    }

    /// Publishes the cell playing (telemetry).
    fn set_cell(&self, cell: usize) {
        self.cells.publish(CELL, RtValue::I32(cell as i32));
    }

    /// Sets and publishes the completed loops of the playing cell.
    fn set_loop_count(&mut self, loops: u32) {
        self.loop_count = loops;
        let shown = loops.min(i32::MAX as u32) as i32;
        self.cells.publish(LOOP_COUNT, RtValue::I32(shown));
    }

    fn get_step(&self, sequence_index: usize, step_index: usize) -> Step {
        self.sequences
            .get(sequence_index)
            .and_then(|sequence| sequence.get(step_index))
            .cloned()
            .unwrap_or_default()
    }

    fn start_step(&mut self) {
        let step = self.get_step(self.current_sequence, self.current_step);
        // The look-ahead stays within the cell: a held first step never
        // continues the note before it, and a decorated one plays its chain
        // on the beat.
        let next_index = self.current_step + 1;
        let next = (next_index < self.step_count())
            .then(|| self.get_step(self.current_sequence, next_index));
        let gate_length = if !step.held {
            step.gate_length.unwrap_or(self.gate_length)
        } else if next.as_ref().is_some_and(|next| next.note.is_some()) {
            // Release in time for the new note to retrigger.
            self.gate_length
        } else {
            1.0
        };
        self.voice.start_step(StepCue {
            step,
            gate_length,
            bridges: next.as_ref().is_some_and(|next| next.held),
            next,
            // Only the note the voice holds counts here.
            gate_was_high: false,
        });
    }

    /// Ends one-shot playback: silence the voice and latch the `ended` gate.
    fn finish(&mut self) {
        self.set_finished(true);
        self.voice.silence();
    }

    /// Updates `finished` and publishes it as the read-only `ended`
    /// control (an event-rate store, not per sample).
    fn set_finished(&mut self, finished: bool) {
        self.finished = finished;
        self.cells.publish(ENDED, RtValue::Bool(finished));
    }

    /// The cell a selection asks for at sample `i`, if one does: the
    /// `select_cell` input while connected, which owns the selection, or
    /// else a request applied since the last sample.
    fn selection_at(&mut self, i: usize) -> Option<usize> {
        let requested = self.requested.take();
        self.inputs.select_cell(i).or(requested)
    }

    fn effective_wait_for_cycle_end(&self, i: usize) -> bool {
        self.inputs.wait_for_cycle_end(i, self.wait_for_cycle_end)
    }

    fn apply_sequence_change(&mut self, sequence_index: usize) {
        let sequence_index = normalize_sequence_index(sequence_index, self.sequences.len());
        // An explicit cell selection re-arms a finished one-shot sequencer.
        self.set_finished(false);
        self.pending_sequence = None;
        self.switch_to_cell(sequence_index);
        self.voice.silence();
        // The new cell's first pitch shows before a clock edge plays it.
        let first = self.get_step(sequence_index, 0);
        self.voice.set_note(first.note);
    }

    /// Plays `cell` from its first step.
    fn switch_to_cell(&mut self, cell: usize) {
        self.current_sequence = cell;
        self.selected = cell;
        self.current_step = 0;
        self.voice.set_note(None);
        self.set_cell(cell);
        self.set_loop_count(0);
    }

    fn request_sequence_change(&mut self, i: usize, sequence_index: usize) {
        if self.sequences.is_empty() {
            self.current_step = 0;
            return;
        }

        let sequence_index = normalize_sequence_index(sequence_index, self.sequences.len());
        self.selected = sequence_index;

        if self.effective_wait_for_cycle_end(i) && !self.finished {
            self.pending_sequence = Some(sequence_index);
        } else {
            self.apply_sequence_change(sequence_index);
        }
    }

    fn advance_sequence_offset(&self, offset: isize) -> usize {
        if self.sequences.is_empty() {
            return 0;
        }

        let len = self.sequences.len() as isize;
        let base = self.selected as isize;
        (base + offset).rem_euclid(len) as usize
    }

    fn step_count(&self) -> usize {
        // In follow-cell-length mode the cycle spans the playing cell's own length, so a
        // cell change of a different length needs no accompanying `step_count`
        // write. Reads the bank the sequencer holds, without a lock.
        // An empty or missing cell falls back to the manual `step_count` control so
        // the cycle length is never zero.
        if self.follow_cell_length {
            match self.sequences.get(self.current_sequence) {
                Some(cell) if !cell.is_empty() => return cell.len().min(MAX_STEPS),
                _ => {}
            }
        }
        self.step_count
    }

    fn process_sample(&mut self, i: usize) {
        let clock = self.inputs.clock(i);
        let reset = self.inputs.reset_gate(i);
        let next_cell = self.inputs.next_cell(i);
        let previous_cell = self.inputs.previous_cell(i);

        if let Some(cell) = self.selection_at(i) {
            let cell = normalize_sequence_index(cell, self.sequences.len());
            if cell != self.selected {
                self.request_sequence_change(i, cell);
            }
        }

        if rises(reset, self.last_reset_in) {
            self.current_step = 0;
            self.voice.silence();
            self.set_finished(false);
        }

        let advances = std::mem::take(&mut self.next_requested)
            .saturating_add(u32::from(rises(next_cell, self.last_next_cell_in)));
        if advances > 0 {
            let target = self.advance_sequence_offset(advances as isize);
            self.request_sequence_change(i, target);
        }

        if rises(previous_cell, self.last_previous_cell_in) {
            let target = self.advance_sequence_offset(-1);
            self.request_sequence_change(i, target);
        }

        // Leaving one_shot mode while finished re-arms playback.
        if self.finished && !self.one_shot {
            self.set_finished(false);
        }

        // Once a one-shot bank has finished, clock edges are ignored until
        // reset or an explicit cell selection.
        if rises(clock, self.last_gate_in) && !self.finished {
            if self.voice.clock_edge() {
                self.advance_step();
            }
            if !self.finished {
                self.start_step();
            }
        }

        let sounding = self.voice.next_sample();
        self.outputs.set(
            i,
            sounding.frequency,
            f32::from(sounding.gate),
            sounding.velocity,
            self.current_step as f32,
            self.current_sequence as f32,
            f32::from(self.finished),
        );

        self.last_gate_in = clock;
        self.last_reset_in = reset;
        self.last_next_cell_in = next_cell;
        self.last_previous_cell_in = previous_cell;
    }

    /// Moves to the step a clock edge starts. At the cycle's end that is the
    /// first step of a cell waiting for it, of the next cell in one-shot
    /// playback (which finishes after the last), or of the same cell again.
    fn advance_step(&mut self) {
        let next_step = self.current_step + 1;
        if next_step < self.step_count() {
            self.current_step = next_step;
        } else if let Some(cell) = self.pending_sequence.take() {
            self.switch_to_cell(cell);
        } else if !self.one_shot {
            self.set_loop_count(self.loop_count.saturating_add(1));
            self.current_step = 0;
        } else if self.current_sequence + 1 < self.sequences.len() {
            self.switch_to_cell(self.current_sequence + 1);
        } else {
            self.finish();
        }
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

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // `select_cell` and `wait_for_cycle_end` select rather than set.
        (index != 4 && index != 5).then_some(0.0)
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
mod request_tests;
#[cfg(test)]
mod tests;
