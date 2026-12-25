//! Input state for the Oscillator module.

use crate::MAX_BLOCK;

pub const INPUTS: [&str; 3] = ["frequency", "frequency_mod", "amplitude_mod"];
pub const FREQUENCY_IN: usize = 0;
pub const FREQUENCY_MOD_IN: usize = 1;
pub const AMPLITUDE_MOD_IN: usize = 2;

pub struct OscillatorInputs {
    frequency: [f32; MAX_BLOCK],
    fm: [f32; MAX_BLOCK],
    am: [f32; MAX_BLOCK],
    frequency_connected: bool,
}

impl OscillatorInputs {
    pub fn new() -> Self {
        Self {
            frequency: [0.0; MAX_BLOCK],
            fm: [0.0; MAX_BLOCK],
            am: [0.0; MAX_BLOCK],
            frequency_connected: false,
        }
    }

    /// Fills an input port's buffer with a constant value.
    pub fn set(&mut self, port: &str, value: f32) -> Result<(), String> {
        match port {
            "frequency" => {
                self.frequency.fill(value);
                self.frequency_connected = true;
                Ok(())
            }
            "frequency_mod" => {
                self.fm.fill(value);
                Ok(())
            }
            "amplitude_mod" => {
                self.am.fill(value);
                Ok(())
            }
            _ => Err(format!("Unknown input port: {}", port)),
        }
    }

    /// Mutable block buffer for the indexed input port. Index matches `INPUTS`.
    #[inline]
    pub fn block_mut(&mut self, index: usize) -> &mut [f32] {
        match index {
            FREQUENCY_IN => &mut self.frequency,
            FREQUENCY_MOD_IN => &mut self.fm,
            _ => &mut self.am,
        }
    }

    /// Records whether an input port is fed by an upstream connection.
    pub fn set_connected(&mut self, index: usize, connected: bool) {
        if index == FREQUENCY_IN {
            self.frequency_connected = connected;
        }
    }

    #[inline]
    pub fn frequency_connected(&self) -> bool {
        self.frequency_connected
    }

    /// Effective frequency at frame `i`: the connected signal or the control default.
    #[inline]
    pub fn frequency(&self, i: usize, control: f32) -> f32 {
        if self.frequency_connected {
            self.frequency[i]
        } else {
            control
        }
    }

    #[inline]
    pub fn fm(&self, i: usize) -> f32 {
        self.fm[i]
    }

    #[inline]
    pub fn am(&self, i: usize) -> f32 {
        self.am[i]
    }
}
