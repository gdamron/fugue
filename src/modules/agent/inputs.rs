//! Input definitions for the Agent module.

use crate::MAX_BLOCK;

/// The input ports, in index order.
pub const INPUTS: [&str; 2] = ["trigger", "reset"];

/// The input ports' buffers.
pub struct AgentInputs {
    trigger: [f32; MAX_BLOCK],
    reset: [f32; MAX_BLOCK],
}

impl AgentInputs {
    /// Every input silent.
    pub fn new() -> Self {
        Self {
            trigger: [0.0; MAX_BLOCK],
            reset: [0.0; MAX_BLOCK],
        }
    }

    /// Fills an input port's buffer with a constant value (control thread / tests).
    pub fn set(&mut self, port: &str, value: f32) -> Result<(), String> {
        match port {
            "trigger" => {
                self.trigger.fill(value);
                Ok(())
            }
            "reset" => {
                self.reset.fill(value);
                Ok(())
            }
            _ => Err(format!("Unknown input port: {}", port)),
        }
    }

    /// Mutable block buffer for the indexed input port. Index matches `INPUTS`.
    #[inline]
    pub fn block_mut(&mut self, index: usize) -> &mut [f32] {
        match index {
            0 => &mut self.trigger,
            _ => &mut self.reset,
        }
    }

    /// Sample `i` of the trigger input.
    #[inline]
    pub fn trigger(&self, i: usize) -> f32 {
        self.trigger[i]
    }

    /// Sample `i` of the reset input.
    #[inline]
    pub fn reset(&self, i: usize) -> f32 {
        self.reset[i]
    }
}

impl Default for AgentInputs {
    fn default() -> Self {
        Self::new()
    }
}
