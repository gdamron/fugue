//! Control scheduler module for beat-synced automation of module controls.
//!
//! The scheduler is the interpretation layer's tool: it applies control
//! changes (mixer levels, tempo, pedal lanes) at musical positions instead of
//! by hand at performance time. Score-derived facts (dynamics, tempo) compile
//! *into* schedules; the score itself stays untouched.
//!
//! # Steps
//!
//! A step is one gate of the clock output patched into `clock`, the gate
//! that drives the sequencers: `beat` for beats, `beat_x4` for quarter
//! beats, and so on. On any other signal it is a rising edge.
//!
//! At the top level of an invention every entry lands on the exact sample
//! of its step, whatever the block boundaries: the graph's request drain
//! plays the schedule in place, on a clock's position (see
//! `crate::control_request::BeatTable`) or on another signal's edges (see
//! `crate::control_request::EdgeCursors`). On a clock, the clock's reset
//! starts the schedule again; on another signal, the `reset` input does.
//!
//! Inside a development, or in a feedback group, the scheduler plays the
//! schedule itself, counting edges of `clock`. Its writes reach a target as
//! the target starts a block, so an entry can land up to a block early. A
//! schedule that must be exact stays at the top level.
//!
//! Only a declared control can be scheduled, and what it does with a change
//! is its own: a mixer level glides over
//! [`GAIN_RAMP_MS`](crate::modules::mixer::GAIN_RAMP_MS), so a cut is a fade
//! rather than a click. Gating or panning that must be sample-exact goes
//! through the mixer's level and pan inputs. When two schedulers write one
//! control at one sample, the later module's write lands.
//!
//! # Ramps
//!
//! An entry with `ramp_steps: N` leaves the control's current value at step
//! `at_step` and arrives exactly at `value` on the sample of step
//! `at_step + N`, on a straight line. A later entry on the control, from any
//! scheduler, ends the ramp where it stands.
//!
//! # Holds
//!
//! A user's, an agent's or a script's write to a control holds it until the
//! schedule's next entry on it: a ramp then running is abandoned, and a
//! ramp starting next leaves from the held value (see
//! `docs/control-model.md`).
//!
//! # Example Invention
//!
//! ```json
//! {
//!   "modules": [
//!     { "id": "clock", "type": "clock", "config": { "bpm": 120.0 } },
//!     { "id": "mixer", "type": "mixer", "config": { "channel_count": 2 } },
//!     {
//!       "id": "automation",
//!       "type": "control_scheduler",
//!       "config": {
//!         "schedule": [
//!           { "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.2 },
//!           { "at_step": 8, "module": "mixer", "control": "level.0", "value": 1.0, "ramp_steps": 8 },
//!           { "at_step": 16, "module": "clock", "control": "bpm", "value": 90.0 }
//!         ]
//!       }
//!     }
//!   ],
//!   "connections": [
//!     { "from": "clock", "from_port": "beat", "to": "automation", "to_port": "clock" }
//!   ]
//! }
//! ```
//!
//! Schedules are plain JSON data, so they can be spliced in via `$asset`
//! references and replaced during playback through the `schedule` control.
//! A replacement is resolved on a control thread and handed to the scheduler
//! whole, as a payload request: the audio thread adopts it between blocks
//! without allocating, freeing or locking, and the schedule it replaces is
//! retired off the audio thread. Entries at or before the current step have
//! had their boundary; only later ones fire.
//!
//! # Tempo maps
//!
//! A scheduler can also compile a score's tempo map into tempo automation. Set
//! `tempo_map` to a `[{ at_step, bpm }]` array (typically spliced from a
//! `fugue.score.v1` asset) and the module appends one schedule entry per
//! change, writing the target clock's tempo at each step boundary:
//!
//! ```json
//! {
//!   "id": "tempo",
//!   "type": "control_scheduler",
//!   "config": {
//!     "tempo_map": { "$asset": "score", "path": "/tempo_map" },
//!     "tempo_module": "clock",
//!     "tempo_scale": 1.0
//!   }
//! }
//! ```
//!
//! `tempo_module` (default `"clock"`) and `tempo_control` (default `"bpm"`)
//! name the control to write; `tempo_scale` (default `1.0`) is the invention's
//! interpretation knob, since the score records the notated quarter-note
//! tempo and the invention decides how its clock realizes it. Compiled tempo
//! entries merge with any explicit `schedule`. Patch the same clock output
//! that drives the sequencers into this module's `clock` input.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::control_request::{
    BeatTable, ControlCells, ControlIndex, ControlTable, Counted, Player, Refusal, TableEntry,
    TableValue,
};
use crate::payload::{Payload, Retired};
use crate::traits::ControlMeta;
use crate::Module;

pub use self::controls::ControlSchedulerControls;
pub use self::factory::ControlSchedulerFactory;
pub use self::schedule::{ScheduleEntry, ScheduleValue};

pub(crate) use self::controls::{Rebind, Written};
#[cfg(test)]
pub(crate) use self::factory::attach_from_handle;
pub(crate) use self::factory::{attach_from_handle_resolving, name_unattached_from_handles};
pub(crate) use self::resolved::schedule_targets;
pub(crate) use self::schedule::SurfaceDirectory;

mod beat_table;
mod controls;
mod factory;
mod ramp;
mod resolved;
mod schedule;

use super::ports::{InputPorts, OutputPorts};
use controls::{SCHEDULE, TABLE};
use ramp::ActiveRamp;
use resolved::{same_plan, ResolvedSchedule};
use schedule::ResolvedEntry;

/// Module type id, shared with the runtime attachment points.
pub const CONTROL_SCHEDULER_TYPE_ID: &str = "control_scheduler";

const INPUTS: [&str; 2] = ["clock", "reset"];
const CLOCK_IN: usize = 0;
const RESET_IN: usize = 1;
const OUTPUTS: [&str; 1] = ["step"];

/// The next scheduler's [`BeatTable::id`]: never reused.
static NEXT_TABLE: AtomicUsize = AtomicUsize::new(1);

/// Applies scheduled control changes on clock-gate step boundaries.
///
/// # Inputs
///
/// - `clock` - Clock input (a gate of the clock output patched here, or a
///   rising edge of any other signal, is a step)
/// - `reset` - Reset input (a rising edge restarts the schedule from step
///   0, except on a clock's gate at the top level, where the clock's reset
///   does)
///
/// # Outputs
///
/// - `step` - Current step index (-1.0 before the first gate edge)
pub struct ControlScheduler {
    ctrl: ControlSchedulerControls,
    /// The declared `schedule` control's cells (see [`Module::declared`]).
    cells: Arc<ControlCells>,

    /// Adopted schedule, preloaded and sorted by `at` (audio-thread owned;
    /// handed over whole by the `schedule` payload, see [`resolved`]).
    entries: Vec<ResolvedEntry>,
    /// Next schedule entry to fire.
    cursor: usize,
    /// Current step index; -1 before the first gate edge.
    current_step: i64,

    /// Ramps in flight. Capacity is reserved with the schedule for every
    /// ramp entry in it, so pushes never allocate on the audio thread.
    ramps: Vec<ActiveRamp>,

    /// Duration of one step in samples, measured between gate edges.
    step_duration_samples: u32,
    /// Samples since the last gate edge (0 on the edge frame).
    samples_since_gate: u32,
    first_gate_received: bool,

    last_gate_in: f32,
    last_reset_in: f32,

    /// Its schedule as the graph's drain plays it (see [`BeatTable`]): its
    /// id, the plan it plays (changed by every adoption but a retarget),
    /// who plays it (a [`Player`]), and the step the drain last told it,
    /// with whether that step began on the sample it was told for.
    table: usize,
    plan: u64,
    player: AtomicU8,
    told_step: AtomicI64,
    told_began: AtomicBool,
    /// Who played its last block: the first block another plays in takes
    /// up from the step reached.
    followed: Player,

    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
}

impl ControlScheduler {
    /// Creates a new scheduler sharing the given controls. It plays nothing
    /// until its resolved schedule is handed to it, which binding its
    /// controls does once they are attached.
    pub fn new(sample_rate: u32, controls: ControlSchedulerControls) -> Self {
        Self {
            cells: controls.cells(),
            ctrl: controls,
            entries: Vec::new(),
            cursor: 0,
            current_step: -1,
            ramps: Vec::new(),
            step_duration_samples: sample_rate / 2, // Default ~120 BPM
            samples_since_gate: 0,
            first_gate_received: false,
            last_gate_in: 0.0,
            last_reset_in: 0.0,
            table: NEXT_TABLE.fetch_add(1, Ordering::Relaxed),
            plan: 0,
            player: AtomicU8::new(Player::Module as u8),
            told_step: AtomicI64::new(-1),
            told_began: AtomicBool::new(false),
            followed: Player::Module,
            inputs: InputPorts::new(&INPUTS),
            outputs: OutputPorts::new(&OUTPUTS, [-1.0]),
        }
    }

    /// Returns a reference to the scheduler controls.
    pub fn controls(&self) -> &ControlSchedulerControls {
        &self.ctrl
    }

    /// Plays `next` from here on, handing back the schedule it replaces in
    /// `next`'s box. Ramps in flight are abandoned, holding their last
    /// written value; entries at or before the current step have had their
    /// boundary, so only later ones fire. A retarget of the schedule it
    /// plays only swaps the targets in, and ramps carry on. Swaps rather
    /// than moves, so it allocates, frees and locks nothing.
    fn adopt(&mut self, mut next: Box<ResolvedSchedule>) -> Box<ResolvedSchedule> {
        self.ctrl.set_adopted(next.id);
        if next.retarget && same_plan(&self.entries, &next.entries) {
            // The same entries, re-resolved: only their targets change, so
            // the step and every ramp in flight (by entry index) carry on.
            std::mem::swap(&mut self.entries, &mut next.entries);
            return next;
        }
        std::mem::swap(&mut self.entries, &mut next.entries);
        std::mem::swap(&mut self.ramps, &mut next.ramps);
        self.plan += 1;
        self.ramps.clear();
        self.skip_played();
        next
    }

    /// Moves the cursor past every entry at or before the current step:
    /// those have had their boundary.
    fn skip_played(&mut self) {
        self.cursor = if self.current_step < 0 {
            0
        } else {
            let step = self.current_step as u64;
            self.entries
                .partition_point(|entry| entry.at_step() <= step)
        };
    }

    /// Restarts the schedule: the next gate edge is step 0 again and every
    /// entry re-arms. Ramps in flight are cancelled, holding their last
    /// written value.
    fn reset(&mut self) {
        self.current_step = -1;
        self.cursor = 0;
        self.ramps.clear();
        self.first_gate_received = false;
        self.samples_since_gate = 0;
    }

    /// Fires every schedule entry due at the current step, in schedule
    /// order, on frame `frame` of this block.
    fn fire_due_entries(&mut self, frame: usize) {
        debug_assert!(self.current_step >= 0);
        let step = self.current_step as u64;
        while self.cursor < self.entries.len() && self.entries[self.cursor].at_step() <= step {
            let entry_idx = self.cursor;
            self.cursor += 1;
            self.cancel_conflicting_ramp(entry_idx);
            let entry = &self.entries[entry_idx];
            // The next event on its control takes it back from a hold.
            entry.begin(frame);
            if entry.ramp_steps() == 0 {
                entry.write(entry.entry.value);
                continue;
            }
            // Ramp: sample the control's current value as the start point.
            // Resolution validated the control is numeric; if the target
            // changed shape since, skip rather than misbehave.
            let Some(from) = entry.current_number() else {
                continue;
            };
            let TableValue::Number(to) = entry.entry.value else {
                continue;
            };
            self.ramps.push(ActiveRamp {
                entry_idx,
                from,
                to,
                steps_total: entry.ramp_steps(),
                steps_done: 0,
                begun: entry.entry.target.begun(),
            });
        }
    }

    /// Processes one sample: counts its gates, and plays the schedule
    /// when `play` (the drain plays it otherwise).
    fn process_sample(&mut self, i: usize, play: bool) {
        // Detect rising edges
        let gate_rising = self.inputs.at(CLOCK_IN, i) > 0.5 && self.last_gate_in <= 0.5;
        let reset_rising = self.inputs.at(RESET_IN, i) > 0.5 && self.last_reset_in <= 0.5;

        // Handle reset (takes priority)
        if reset_rising {
            self.reset();
        }

        if gate_rising {
            // Measure step duration from the previous edge
            if self.first_gate_received && self.samples_since_gate > 0 {
                self.step_duration_samples = self.samples_since_gate;
            }
            self.first_gate_received = true;
            self.samples_since_gate = 0;

            self.current_step += 1;
            if play {
                self.advance_ramps_on_edge();
                self.fire_due_entries(i);
            }
        } else if play {
            self.update_ramps_between_edges();
        }

        // Count samples for step duration measurement
        self.samples_since_gate = self.samples_since_gate.saturating_add(1);

        self.outputs.set(i, [self.current_step as f32]);

        // Store for edge detection
        self.last_gate_in = self.inputs.at(CLOCK_IN, i);
        self.last_reset_in = self.inputs.at(RESET_IN, i);
    }
}

impl Module for ControlScheduler {
    fn name(&self) -> &str {
        "ControlScheduler"
    }

    fn process(&mut self, frames: usize) -> bool {
        let player = self.player();
        let was = std::mem::replace(&mut self.followed, player);
        if player == Player::Clock {
            self.follow_drain(frames);
        } else {
            if was == Player::Clock {
                // The drain may have played a step since the last block.
                self.take_told();
            } else if was != player {
                // The other player played the entries up to this step, and
                // ramps in flight stop where they stand.
                self.skip_played();
                self.ramps.clear();
            }
            // On its edges the drain plays the entries, on the steps
            // counted here (see `crate::control_request::BeatTable`).
            let play = player == Player::Module;
            for i in 0..frames {
                self.process_sample(i, play);
            }
        }
        // Mirror the step counter into the controls at block rate.
        self.ctrl.set_step(self.current_step);
        true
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

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(port)
    }

    /// The targets its controls record. A graph compiles its process order
    /// on the audio thread only as a fallback (after a block size change),
    /// and then never waits for the control thread holding them: it orders
    /// by the schedule playing instead.
    fn control_targets(&self) -> Vec<String> {
        self.ctrl.try_target_module_ids().unwrap_or_else(|| {
            let mut ids: Vec<String> = Vec::new();
            for entry in &self.entries {
                if !ids.contains(&entry.module) {
                    ids.push(entry.module.clone());
                }
            }
            ids
        })
    }

    #[allow(private_interfaces)]
    fn beat_table(&self) -> Option<&dyn BeatTable> {
        Some(self)
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    /// Takes a resolved schedule whole (see [`resolved`]); the one it
    /// replaces goes back to be retired off the audio thread.
    #[allow(private_interfaces)]
    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        if control != SCHEDULE {
            return Err((Refusal::Unsupported, payload));
        }
        match payload.take_owned::<ResolvedSchedule>() {
            Ok(next) => Ok(self.adopt(next).into()),
            Err(payload) => Err((Refusal::Invalid, payload)),
        }
    }

    fn controls(&self) -> Vec<ControlMeta> {
        use crate::ControlSurface;
        self.ctrl.controls()
    }

    fn get_control(&self, key: &str) -> Result<f32, String> {
        match key {
            "step" => Ok(self.current_step as f32),
            _ => Err(format!("Unknown control: {}", key)),
        }
    }

    fn set_control(&mut self, key: &str, _value: f32) -> Result<(), String> {
        Err(format!("Control '{}' is not numeric-settable", key))
    }
}

#[cfg(test)]
impl ControlScheduler {
    /// Hands the scheduler what its controls were written since the last
    /// call, as binding them to run does, leaving them taking writes for
    /// the next: a unit test's stand-in for a graph's request drain.
    pub(crate) fn settle(&mut self) {
        use crate::ControlSurface;
        let ctrl = self.ctrl.clone();
        ctrl.bind(
            crate::invention::declared::Route::Building(Vec::new()),
            self,
        );
    }
}

#[cfg(test)]
mod declared_tests;
#[cfg(test)]
mod factory_tests;
#[cfg(test)]
mod payload_tests;
#[cfg(test)]
mod player_tests;
#[cfg(test)]
mod queued_event_tests;
#[cfg(test)]
mod tests;
