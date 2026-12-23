//! The ramps a scheduler playing its own schedule runs, from its steps.

use super::*;
use crate::control_request::ramp_value;

/// A ramp in flight: linear interpolation of one numeric control across step
/// boundaries. Holds an index into the adopted schedule, never owned data, so
/// activating and completing ramps is allocation-free.
pub(super) struct ActiveRamp {
    /// Index into the adopted `entries`.
    pub(super) entry_idx: usize,
    /// Control value sampled when the ramp fired.
    pub(super) from: f32,
    /// Scheduled arrival value.
    pub(super) to: f32,
    /// Total ramp length in steps (>= 1).
    pub(super) steps_total: u64,
    /// Step boundaries crossed since the ramp fired.
    pub(super) steps_done: u64,
    /// When its entry began: one begun on its control since, by the drain
    /// or another scheduler, replaced it (see `TableTarget::begun`).
    pub(super) begun: u64,
}

impl ActiveRamp {
    /// Its value `steps` after its start. Progress is taken in `f32`, where
    /// the drain's edge ramps take a boundary's in `f64`: one schedule's
    /// values can differ in the last bit by who plays it.
    fn value(&self, steps: f32) -> TableValue {
        let progress = (steps / self.steps_total as f32).min(1.0);
        TableValue::Number(ramp_value(self.from, self.to, f64::from(progress)))
    }

    /// Whether a newer entry on its control, from anywhere, replaced it.
    fn replaced(&self, entry: &ResolvedEntry) -> bool {
        entry.entry.target.begun() > self.begun
    }
}

impl ControlScheduler {
    /// Cancels any ramp in flight that writes the same control as `entry_idx`
    /// (a newer scheduled change supersedes it).
    pub(super) fn cancel_conflicting_ramp(&mut self, entry_idx: usize) {
        let entries = &self.entries;
        let target = &entries[entry_idx];
        self.ramps.retain(|ramp| {
            let ramp_entry = &entries[ramp.entry_idx];
            ramp_entry.module != target.module || ramp_entry.control != target.control
        });
    }

    /// Advances ramps in flight across a step boundary, writing the value
    /// there: exactly `to` on the final one.
    pub(super) fn advance_ramps_on_edge(&mut self) {
        let entries = &self.entries;
        self.ramps.retain_mut(|ramp| {
            ramp.steps_done += 1;
            let entry = &entries[ramp.entry_idx];
            if ramp.replaced(entry) {
                false
            } else if ramp.steps_done >= ramp.steps_total {
                entry.write(TableValue::Number(ramp.to));
                false
            } else {
                // A ramp held off by a higher tier is abandoned.
                entry.write(ramp.value(ramp.steps_done as f32))
            }
        });
    }

    /// Writes interpolated values for ramps in flight between step
    /// boundaries. Progress within the step is estimated from the measured
    /// step duration, holding at the next boundary until its edge arrives.
    pub(super) fn update_ramps_between_edges(&mut self) {
        if self.ramps.is_empty() {
            return;
        }
        let duration = self.step_duration_samples.max(1) as f32;
        let frac = (self.samples_since_gate as f32 / duration).min(1.0);
        let entries = &self.entries;
        // A ramp held off by a higher tier is abandoned.
        self.ramps.retain(|ramp| {
            let entry = &entries[ramp.entry_idx];
            !ramp.replaced(entry) && entry.write(ramp.value(ramp.steps_done as f32 + frac))
        });
    }
}
