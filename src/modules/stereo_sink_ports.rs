//! The ports of a sink that takes stereo audio and passes it on: a mono
//! `audio` port mixed into both sides, and one port for each side.

use crate::MAX_BLOCK;

/// The port names, the same for inputs and outputs.
pub(crate) const PORTS: [&str; 3] = ["audio", "audio_left", "audio_right"];

/// The input blocks.
pub(crate) struct StereoSinkInputs {
    audio: [f32; MAX_BLOCK],
    audio_left: [f32; MAX_BLOCK],
    audio_right: [f32; MAX_BLOCK],
}

impl StereoSinkInputs {
    /// Silent blocks.
    pub(crate) fn new() -> Self {
        Self {
            audio: [0.0; MAX_BLOCK],
            audio_left: [0.0; MAX_BLOCK],
            audio_right: [0.0; MAX_BLOCK],
        }
    }

    /// Fills an input port's block with one value.
    pub(crate) fn set(&mut self, port: &str, value: f32) -> Result<(), String> {
        match port {
            "audio" => {
                self.audio.fill(value);
                Ok(())
            }
            "audio_left" => {
                self.audio_left.fill(value);
                Ok(())
            }
            "audio_right" => {
                self.audio_right.fill(value);
                Ok(())
            }
            _ => Err(format!("Unknown input port: {}", port)),
        }
    }

    /// Mutable block buffer for the indexed input port. Index matches [`PORTS`].
    #[inline]
    pub(crate) fn block_mut(&mut self, index: usize) -> &mut [f32] {
        match index {
            0 => &mut self.audio,
            1 => &mut self.audio_left,
            _ => &mut self.audio_right,
        }
    }

    /// The left side at frame `i`, with the mono port mixed in.
    #[inline]
    pub(crate) fn audio_left(&self, i: usize) -> f32 {
        self.audio_left[i] + self.audio[i]
    }

    /// The right side at frame `i`, with the mono port mixed in.
    #[inline]
    pub(crate) fn audio_right(&self, i: usize) -> f32 {
        self.audio_right[i] + self.audio[i]
    }
}

/// The output blocks.
pub(crate) struct StereoSinkOutputs {
    audio: [f32; MAX_BLOCK],
    audio_left: [f32; MAX_BLOCK],
    audio_right: [f32; MAX_BLOCK],
}

impl StereoSinkOutputs {
    /// Silent blocks.
    pub(crate) fn new() -> Self {
        Self {
            audio: [0.0; MAX_BLOCK],
            audio_left: [0.0; MAX_BLOCK],
            audio_right: [0.0; MAX_BLOCK],
        }
    }

    /// Writes frame `i`; the mono port carries the mean of both sides.
    #[inline]
    pub(crate) fn set(&mut self, i: usize, left: f32, right: f32) {
        self.audio[i] = (left + right) * 0.5;
        self.audio_left[i] = left;
        self.audio_right[i] = right;
    }

    /// The left block, for a sink's monitor mix.
    #[inline]
    pub(crate) fn left_block(&self) -> &[f32] {
        &self.audio_left
    }

    /// The right block, for a sink's monitor mix.
    #[inline]
    pub(crate) fn right_block(&self) -> &[f32] {
        &self.audio_right
    }

    /// Block buffer for the indexed output port. Index matches [`PORTS`].
    #[inline]
    pub(crate) fn block(&self, index: usize) -> &[f32] {
        match index {
            0 => &self.audio,
            1 => &self.audio_left,
            _ => &self.audio_right,
        }
    }

    /// The first sample of an output port's block.
    pub(crate) fn get(&self, port: &str) -> Result<f32, String> {
        match port {
            "audio" => Ok(self.audio[0]),
            "audio_left" => Ok(self.audio_left[0]),
            "audio_right" => Ok(self.audio_right[0]),
            _ => Err(format!("Unknown output port: {}", port)),
        }
    }
}
