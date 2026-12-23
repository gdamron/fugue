//! The block buffers behind a module's ports, one per name in its port list.
//!
//! A port is addressed by its index in that list. An index past the end is
//! the last port, so no caller can make the audio thread panic.

use crate::MAX_BLOCK;

type Blocks<const N: usize> = [[f32; MAX_BLOCK]; N];

fn position(names: &[&str], port: &str) -> Option<usize> {
    names.iter().position(|name| *name == port)
}

/// Whether a gate or trigger input rises: high now, and low on the sample
/// before.
#[inline]
pub(crate) fn rises(now: f32, before: f32) -> bool {
    now > 0.5 && before <= 0.5
}

/// A module's input blocks, and which of them something is connected to.
pub(crate) struct InputPorts<const N: usize> {
    names: &'static [&'static str; N],
    blocks: Blocks<N>,
    connected: [bool; N],
}

impl<const N: usize> InputPorts<N> {
    /// Silent, unconnected inputs named `names`.
    pub fn new(names: &'static [&'static str; N]) -> Self {
        Self {
            names,
            blocks: [[0.0; MAX_BLOCK]; N],
            connected: [false; N],
        }
    }

    /// Fills `port`'s block with `value` and marks it connected.
    pub fn set(&mut self, port: &str, value: f32) -> Result<(), String> {
        let index =
            position(self.names, port).ok_or_else(|| format!("Unknown input port: {port}"))?;
        self.blocks[index].fill(value);
        self.connected[index] = true;
        Ok(())
    }

    /// Records whether something is connected to the port at `index`.
    pub fn set_connected(&mut self, index: usize, connected: bool) {
        if let Some(flag) = self.connected.get_mut(index) {
            *flag = connected;
        }
    }

    /// Whether something is connected to the port at `index`.
    #[inline]
    pub fn connected(&self, index: usize) -> bool {
        self.connected[index]
    }

    /// Frame `i` of the port at `index`.
    #[inline]
    pub fn at(&self, index: usize, i: usize) -> f32 {
        self.blocks[index][i]
    }

    /// The block of the port at `index`, for its source to fill.
    #[inline]
    pub fn block_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.blocks[index.min(N - 1)]
    }
}

/// A module's output blocks.
pub(crate) struct OutputPorts<const N: usize> {
    names: &'static [&'static str; N],
    blocks: Blocks<N>,
}

impl<const N: usize> OutputPorts<N> {
    /// Outputs named `names`, each reading its value in `initial` until a
    /// frame is written.
    pub fn new(names: &'static [&'static str; N], initial: [f32; N]) -> Self {
        Self {
            names,
            blocks: initial.map(|value| [value; MAX_BLOCK]),
        }
    }

    /// Writes frame `i` of every port, in the order of their names.
    #[inline]
    pub fn set(&mut self, i: usize, frame: [f32; N]) {
        for (block, value) in self.blocks.iter_mut().zip(frame) {
            block[i] = value;
        }
    }

    /// The block of the port at `index`.
    #[inline]
    pub fn block(&self, index: usize) -> &[f32] {
        &self.blocks[index.min(N - 1)]
    }

    /// The first frame of `port`.
    pub fn get(&self, port: &str) -> Result<f32, String> {
        position(self.names, port)
            .map(|index| self.blocks[index][0])
            .ok_or_else(|| format!("Unknown output port: {port}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_are_found_by_name_and_index_and_remember_their_connection() {
        let mut inputs = InputPorts::new(&["clock", "reset"]);
        assert!(!inputs.connected(1));
        inputs.set("reset", 0.5).unwrap();
        assert_eq!((inputs.at(0, 3), inputs.at(1, 3)), (0.0, 0.5));
        assert!(!inputs.connected(0) && inputs.connected(1));
        inputs.set_connected(1, false);
        assert!(!inputs.connected(1));
        inputs.block_mut(9)[3] = 2.0;
        assert_eq!(inputs.at(1, 3), 2.0, "past the end is the last port");
        let error = inputs.set("gate", 1.0).unwrap_err();
        assert_eq!(error, "Unknown input port: gate");
    }

    #[test]
    fn an_input_rises_from_at_most_a_half_to_above_it() {
        assert!(rises(1.0, 0.0) && rises(0.51, 0.5));
        assert!(!rises(0.5, 0.0) && !rises(1.0, 0.51));
        assert!(!rises(f32::NAN, 0.0) && !rises(1.0, f32::NAN));
    }

    #[test]
    fn outputs_read_their_initial_values_until_a_frame_is_written() {
        let mut outputs = OutputPorts::new(&["gate", "velocity"], [0.0, 1.0]);
        assert_eq!(outputs.get("velocity"), Ok(1.0));
        outputs.set(0, [1.0, 0.25]);
        assert_eq!((outputs.get("gate"), outputs.block(1)[0]), (Ok(1.0), 0.25));
        assert_eq!(outputs.block(9), outputs.block(1));
        let error = outputs.get("step").unwrap_err();
        assert_eq!(error, "Unknown output port: step");
    }
}
