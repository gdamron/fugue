//! The block buffers behind a module's ports, one per name in its port list.
//!
//! A port is addressed by its index in that list. A block asked for past the
//! end is the last port's, so no caller of a module can make the audio thread
//! panic; a module reads its own frames by an index it knows.
//!
//! The names stay out of these structs: a reference beside the blocks makes
//! the compiler lay them out ahead of a module's own state, which it then
//! stores and reloads around every frame written.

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
    blocks: Blocks<N>,
    connected: [bool; N],
}

impl<const N: usize> InputPorts<N> {
    /// Silent, unconnected inputs.
    pub fn new() -> Self {
        Self {
            blocks: [[0.0; MAX_BLOCK]; N],
            connected: [false; N],
        }
    }

    /// Fills the block of `port`, one of `names`, with `value` and marks it
    /// connected.
    pub fn set(&mut self, names: &[&str; N], port: &str, value: f32) -> Result<(), String> {
        let index = position(names, port).ok_or_else(|| format!("Unknown input port: {port}"))?;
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

    /// Frame `i` of the port at `index`, while something is connected to it.
    #[inline]
    pub fn patched(&self, index: usize, i: usize) -> Option<f32> {
        self.connected[index].then(|| self.blocks[index][i])
    }

    /// The block of the port at `index`.
    #[inline]
    pub fn block(&self, index: usize) -> &[f32; MAX_BLOCK] {
        &self.blocks[index.min(N - 1)]
    }

    /// The block of the port at `index`, for its source to fill.
    #[inline]
    pub fn block_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.blocks[index.min(N - 1)]
    }
}

/// A module's output blocks.
pub(crate) struct OutputPorts<const N: usize> {
    blocks: Blocks<N>,
}

impl<const N: usize> OutputPorts<N> {
    /// Outputs that each read their value in `initial` until a frame is
    /// written.
    pub fn new(initial: [f32; N]) -> Self {
        Self {
            blocks: initial.map(|value| [value; MAX_BLOCK]),
        }
    }

    /// Writes frame `i` of every port, in the order of their names. Up to four
    /// are written by constant index, which shows the compiler that the writes
    /// miss the module's own state, so it can stay in registers. For more, the
    /// loop is faster.
    #[inline]
    pub fn set(&mut self, i: usize, frame: [f32; N]) {
        if N > 4 {
            for (block, value) in self.blocks.iter_mut().zip(frame) {
                block[i] = value;
            }
            return;
        }
        if N > 0 {
            self.blocks[0][i] = frame[0];
        }
        if N > 1 {
            self.blocks[1][i] = frame[1];
        }
        if N > 2 {
            self.blocks[2][i] = frame[2];
        }
        if N > 3 {
            self.blocks[3][i] = frame[3];
        }
    }

    /// The block of the port at `index`.
    #[inline]
    pub fn block(&self, index: usize) -> &[f32] {
        &self.blocks[index.min(N - 1)]
    }

    /// The block of the port at `index`, to write a run of frames at once.
    #[inline]
    pub fn block_mut(&mut self, index: usize) -> &mut [f32; MAX_BLOCK] {
        &mut self.blocks[index.min(N - 1)]
    }

    /// Whether every port carries exactly zero on frame `i`.
    pub fn silent_at(&self, i: usize) -> bool {
        self.blocks.iter().all(|block| block[i] == 0.0)
    }

    /// The first frame of `port`, one of `names`.
    pub fn get(&self, names: &[&str; N], port: &str) -> Result<f32, String> {
        position(names, port)
            .map(|index| self.blocks[index][0])
            .ok_or_else(|| format!("Unknown output port: {port}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN: [&str; 2] = ["clock", "reset"];
    const OUT: [&str; 2] = ["gate", "velocity"];

    #[test]
    fn inputs_are_found_by_name_and_index_and_remember_their_connection() {
        let mut inputs = InputPorts::new();
        assert!(!inputs.connected(1));
        inputs.set(&IN, "reset", 0.5).unwrap();
        assert_eq!((inputs.at(0, 3), inputs.at(1, 3)), (0.0, 0.5));
        assert!(!inputs.connected(0) && inputs.connected(1));
        assert_eq!(
            (inputs.patched(0, 3), inputs.patched(1, 3)),
            (None, Some(0.5))
        );
        inputs.set_connected(1, false);
        assert!(!inputs.connected(1));
        inputs.block_mut(9)[3] = 2.0;
        assert_eq!(inputs.at(1, 3), 2.0, "past the end is the last port");
        let error = inputs.set(&IN, "gate", 1.0).unwrap_err();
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
        let mut outputs = OutputPorts::new([0.0, 1.0]);
        assert_eq!(outputs.get(&OUT, "velocity"), Ok(1.0));
        outputs.set(0, [1.0, 0.25]);
        assert_eq!(
            (outputs.get(&OUT, "gate"), outputs.block(1)[0]),
            (Ok(1.0), 0.25)
        );
        assert_eq!(outputs.block(9), outputs.block(1));
        outputs.block_mut(0)[1] = -0.0;
        outputs.block_mut(1)[1] = 0.0;
        assert!(outputs.silent_at(1) && !outputs.silent_at(0));
        let error = outputs.get(&OUT, "step").unwrap_err();
        assert_eq!(error, "Unknown output port: step");
    }
}
