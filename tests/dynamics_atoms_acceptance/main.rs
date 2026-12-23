//! Acceptance tests for the dynamics atoms `gain`, `follower` and
//! `gain_curve`, written from their spec alone: the issue's definition of done
//! and the pinned interface (`gain`: `audio` + `decibels_mod` in, controls
//! `decibels`, `decibels_mod_depth`, `invert`; `follower`: `audio_left`,
//! `audio_right`, `sidechain` in, `level` out, controls `attack`, `release`,
//! `sidechain_mix`, `highpass`; `gain_curve`: `level` in, `decibels` out,
//! controls `threshold`, `ratio`, `knee`). They drive only the public API
//! (`ModuleRegistry`, `GraphModule`, `Module`).
//!
//! `gain_curve`: the static curve against its design. `follower`: attack and
//! release times, the highpass and non-finite input. `gain`: how
//! `decibels_mod` adds up, and changes without a click.
//!
//! Assumptions beyond the spec are marked "Assumption" in the doc comment of
//! the test that makes them. Run with `cargo test --release --test
//! dynamics_atoms_acceptance`.

#[path = "../support/signal.rs"]
mod signal;
#[path = "../support/unit.rs"]
mod unit;

mod follower;
mod gain;
mod gain_curve;

pub use serde_json::{json, Value};
pub use signal::{max_step, peak};
pub use unit::*;
