//! WebAssembly backend for [`AudioFileSink`].
//!
//! There is no background thread or filesystem here: the JS host drives
//! rendering synchronously and reads the recording as WAV bytes afterwards
//! (FLAC is not supported on wasm).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::memory::{MemoryRecording, MemorySinkConfig};
use super::{AudioFileSink, AudioFileSinkHandle};

/// Shared handle type used by [`AudioFileSink`] on wasm targets.
pub(super) type SharedHandle = Arc<MemoryRecording>;

/// Builds the module from its config.
pub(super) fn build(
    config: &serde_json::Value,
    sample_rate: u32,
) -> Result<(AudioFileSink, AudioFileSinkHandle), Box<dyn std::error::Error>> {
    let config = MemorySinkConfig::read(config, sample_rate)?;
    AudioFileSink::new_wasm(
        sample_rate,
        config.soft_clip,
        config.monitor,
        config.max_frames,
    )
}

impl AudioFileSink {
    /// A sink recording up to `max_frames` frames in memory, and the handle
    /// that reads them. Refuses a `max_frames` of zero, or past what memory
    /// holds.
    pub fn new_wasm(
        sample_rate: u32,
        soft_clip: bool,
        monitor: bool,
        max_frames: usize,
    ) -> Result<(Self, AudioFileSinkHandle), Box<dyn std::error::Error>> {
        let shared = Arc::new(MemoryRecording::new(max_frames, sample_rate)?);
        Ok(Self::from_shared(shared, soft_clip, monitor))
    }
}

impl MemoryRecording {
    /// The in-memory recording has no destination to open.
    #[inline]
    pub(super) fn activate(&self) {}

    /// An in-memory recording cannot fail.
    pub(super) fn error(&self) -> Option<String> {
        None
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }
}

impl AudioFileSinkHandle {
    /// The recording as a 32-bit float WAV file. Refused until
    /// [`Self::finish`].
    pub fn wav_bytes(&self) -> Result<Vec<u8>, String> {
        self.shared.wav_bytes()
    }
}
