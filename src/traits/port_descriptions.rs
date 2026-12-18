//! What each of a module type's ports carries, in a line a person or an
//! agent reads before connecting it.
//!
//! A label names a port; a description says what flows through it: a pitch
//! in Hz, a level from 0 to 1, or a gate, and for a gate whether it is a
//! short pulse or held for a length of time. A type declares a description
//! for each port it has; one it leaves out lists none.

/// The descriptions a module type declares for its ports, each a port's
/// name and its one-line description.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PortDescriptions {
    /// Descriptions of input ports, by port name.
    pub inputs: &'static [(&'static str, &'static str)],
    /// Descriptions of output ports, by port name.
    pub outputs: &'static [(&'static str, &'static str)],
}

impl PortDescriptions {
    /// No descriptions.
    pub const NONE: Self = Self {
        inputs: &[],
        outputs: &[],
    };
}
