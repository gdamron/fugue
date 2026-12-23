//! The ramps a scheduler playing its own schedule runs, from its steps.

use super::*;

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
    /// Whether a newer entry on its control, from anywhere, replaced it.
    fn replaced(&self, entry: &ResolvedEntry) -> bool {
        entry.entry.target.begun() > self.begun
    }
}

/// The ramp value `from + (to - from) * progress` for `progress` in `[0, 1]`.
///
/// Computed in `f64`: `to - from` overflows `f32` when the endpoints are far
/// apart (`f32::MIN` to `f32::MAX`), which would write infinities, or NaN at
/// progress 0. Every step is monotonic in `progress`, and the result is kept
/// between the endpoints so rounding never overshoots `to` before the final
/// boundary writes it exactly. Uses `max`/`min` rather than `clamp`, which
/// panics on NaN bounds; a NaN `from` (never written by the scheduler) yields
/// `to`. Allocation-free: safe on the audio thread.
#[inline]
pub(super) fn ramp_value(from: f32, to: f32, progress: f32) -> f32 {
    let (from_wide, to_wide) = (f64::from(from), f64::from(to));
    let value = (from_wide + (to_wide - from_wide) * f64::from(progress)) as f32;
    value.max(from.min(to)).min(from.max(to))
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

    /// Advances ramps in flight across a step boundary, writing the exact
    /// boundary value `from + (to - from) * k / N` (see [`ramp_value`]; and
    /// exactly `to` on the final boundary).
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
                let progress = ramp.steps_done as f32 / ramp.steps_total as f32;
                // A ramp held off by a higher tier is abandoned.
                entry.write(TableValue::Number(ramp_value(ramp.from, ramp.to, progress)))
            }
        });
    }

    /// Writes interpolated values for ramps in flight between step
    /// boundaries. Progress within the step is estimated from the measured
    /// step duration and clamped so the next boundary value is never
    /// overshot before its edge arrives.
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
            if ramp.replaced(entry) {
                return false;
            }
            let progress = ((ramp.steps_done as f32 + frac) / ramp.steps_total as f32).min(1.0);
            let value = ramp_value(ramp.from, ramp.to, progress);
            entry.write(TableValue::Number(value))
        });
    }
}

#[cfg(test)]
#[path = "ramp_tests.rs"]
mod tests;
