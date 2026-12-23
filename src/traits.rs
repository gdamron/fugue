//! What a module is ([`Module`], and [`SinkModule`] for one whose output
//! the engine plays), and the controls it offers ([`ControlSurface`],
//! [`ControlMeta`], [`ControlValue`]).

mod control_hints;
mod control_meta;
mod control_surface;
mod control_validation;
mod control_value;
pub(crate) mod exact_number;
mod feedback_cut;
pub(crate) mod labels;
mod module;
mod port_descriptions;
pub mod rest;
mod sink;
mod stored_notes;

pub use control_hints::{ControlScale, ControlWidget, NumberFormat, NumberHints};
pub use control_meta::{ControlKind, ControlMeta};
pub use control_surface::ControlSurface;
pub use control_validation::ControlSurfaceMap;
pub(crate) use control_validation::{check_finite, check_listed_control, read_only};
pub use control_value::ControlValue;
pub use feedback_cut::FeedbackCut;
pub use labels::{tidy_key, TypeLabels};
pub use module::Module;
pub use port_descriptions::PortDescriptions;
pub use sink::SinkModule;
pub use stored_notes::{StepFields, StoredCells, StoredNotes};

/// Maximum number of frames the engine processes in a single block.
///
/// Modules size their per-port buffers to this length; the signal graph never
/// requests a `frames` count larger than `MAX_BLOCK` in a single
/// [`Module::process`] call. The actual block size used at runtime is
/// configurable (see [`crate::RenderEngine`]) and defaults to
/// [`DEFAULT_BLOCK_SIZE`], but it is always `<= MAX_BLOCK`.
pub const MAX_BLOCK: usize = 1024;

/// Default audio processing block size in frames.
///
/// Chosen as a DAW-typical balance between per-call amortization and
/// feedback/control latency. Configurable per engine instance.
pub const DEFAULT_BLOCK_SIZE: usize = 64;

#[cfg(test)]
mod config_fidelity_tests;
#[cfg(test)]
mod declared_default_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
