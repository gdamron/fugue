//! A one-cell `CellSequencer` driven sample by sample, and gate checks.

use fugue::modules::{CellSequencer, Step};

#[path = "../support/held_gate.rs"]
mod held_gate;
#[path = "../support/signal.rs"]
mod signal;

pub use held_gate::{assert_level, drive, steady, D, RATE};
pub use signal::rises;

/// A cell sequencer playing `cell` (root 60, default gate 0.5) as its only
/// cell, with on-beat grace placement when `on_beat`.
pub fn sequencer(cell: Vec<Step>, on_beat: bool) -> CellSequencer {
    CellSequencer::new(RATE)
        .with_root_note(60)
        .with_step_count(cell.len())
        .with_gate_length(0.5)
        .with_grace_on_beat(on_beat)
        .with_cells(vec![cell])
}

/// Asserts the bridged gate holds through `last + 2 * d + 1` and is low
/// from `last + 2 * d + 2` until `until`.
pub fn assert_release(gate: &[f32], last: usize, d: usize, until: usize, what: &str) {
    assert_level(gate, last + d..last + 2 * d + 2, true, what);
    assert_level(gate, last + 2 * d + 2..until, false, what);
}
