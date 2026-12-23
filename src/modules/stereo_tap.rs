//! What a sink that records or streams its audio, and passes it on, shares
//! with the others: its ports, its monitor and its count of bad samples.

use super::dac::finite_or_silence;
use crate::MAX_BLOCK;

/// The port names, the same for inputs and outputs: a mono port mixed into
/// both sides, and one port for each side.
pub(crate) const PORTS: [&str; 3] = ["audio", "audio_left", "audio_right"];

type Blocks = [[f32; MAX_BLOCK]; PORTS.len()];

/// Stereo audio passing through a sink. Blocks are in the order of [`PORTS`].
pub(crate) struct StereoTap {
    inputs: Blocks,
    outputs: Blocks,
    /// Whether the sink plays what it passes on.
    pub(crate) monitor: bool,
    /// What a sink that does not monitor plays.
    silence: [f32; MAX_BLOCK],
    /// Non-finite samples replaced with silence since the sink was built.
    pub(crate) non_finite_samples: u64,
}

impl StereoTap {
    /// A silent tap.
    pub(crate) fn new(monitor: bool) -> Self {
        Self {
            inputs: [[0.0; MAX_BLOCK]; 3],
            outputs: [[0.0; MAX_BLOCK]; 3],
            monitor,
            silence: [0.0; MAX_BLOCK],
            non_finite_samples: 0,
        }
    }

    /// Hands each frame, the mono port mixed in and anything non-finite
    /// silenced, to `take`, and passes on what it returns. The mono output is
    /// the mean of both sides.
    #[inline]
    pub(crate) fn process(&mut self, frames: usize, mut take: impl FnMut(f32, f32) -> (f32, f32)) {
        let [audio, audio_left, audio_right] = &self.inputs;
        let [mono_out, left_out, right_out] = &mut self.outputs;
        let mut replaced = 0;
        for i in 0..frames {
            let left = finite_or_silence(audio_left[i] + audio[i], &mut replaced);
            let right = finite_or_silence(audio_right[i] + audio[i], &mut replaced);
            let (left, right) = take(left, right);
            mono_out[i] = (left + right) * 0.5;
            left_out[i] = left;
            right_out[i] = right;
        }
        self.non_finite_samples += replaced;
    }

    #[inline]
    pub(crate) fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.inputs[index]
    }

    #[inline]
    pub(crate) fn output_block(&self, index: usize) -> &[f32] {
        &self.outputs[index]
    }

    /// Fills an input port's block with one value.
    pub(crate) fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        let index = index_of(port).ok_or_else(|| format!("Unknown input port: {port}"))?;
        self.inputs[index].fill(value);
        Ok(())
    }

    /// The first sample of an output port's block.
    pub(crate) fn get_output(&self, port: &str) -> Result<f32, String> {
        let index = index_of(port).ok_or_else(|| format!("Unknown output port: {port}"))?;
        Ok(self.outputs[index][0])
    }

    /// What the sink plays: both sides when it monitors, silence otherwise.
    pub(crate) fn sink_block(&self) -> (&[f32], &[f32]) {
        match self.monitor {
            true => (&self.outputs[1], &self.outputs[2]),
            false => (&self.silence, &self.silence),
        }
    }
}

fn index_of(port: &str) -> Option<usize> {
    PORTS.iter().position(|name| *name == port)
}
