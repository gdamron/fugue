//! What a sink that records or streams its audio, and passes it on, shares
//! with the others: its ports, its monitor and its count of bad samples.
//!
//! A port index past the end is the last port, as in [`super::ports`], so no
//! caller can make the audio thread panic.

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
        &mut self.inputs[index.min(PORTS.len() - 1)]
    }

    #[inline]
    pub(crate) fn output_block(&self, index: usize) -> &[f32] {
        &self.outputs[index.min(PORTS.len() - 1)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_is_heard_on_both_sides_and_a_bad_sample_is_silenced() {
        let mut tap = StereoTap::new(true);
        tap.set_input("audio", 0.25).unwrap();
        tap.set_input("audio_left", 0.5).unwrap();
        tap.input_block_mut(2)[1] = f32::NAN;
        tap.process(2, |left, right| (left, right));
        let (left, right) = tap.sink_block();
        assert_eq!(
            (&left[..2], &right[..2]),
            (&[0.75; 2][..], &[0.25, 0.0][..])
        );
        assert_eq!(tap.output_block(0)[..2], [0.5, 0.375]);
        assert_eq!(tap.non_finite_samples, 1);
    }

    #[test]
    fn a_port_past_the_end_is_the_last_and_an_unknown_name_is_refused() {
        let mut tap = StereoTap::new(true);
        tap.input_block_mut(9)[0] = 0.5;
        tap.process(1, |left, right| (left, right));
        assert_eq!(tap.get_output("audio_right"), Ok(0.5));
        assert_eq!(tap.output_block(9)[0], 0.5);
        let unknown = tap.set_input("center", 1.0).unwrap_err();
        assert_eq!(unknown, "Unknown input port: center");
        let unknown = tap.get_output("center").unwrap_err();
        assert_eq!(unknown, "Unknown output port: center");
    }
}
