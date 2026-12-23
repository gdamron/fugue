//! WebAssembly backend for [`AudioFileSink`].
//!
//! There is no background thread or filesystem here: the JS host drives
//! rendering synchronously and reads the recording as WAV bytes afterwards
//! (FLAC is not supported on wasm).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::memory::MemoryRecording;
use super::{AudioFileSink, AudioFileSinkHandle, MONITOR, SOFT_CLIP, TYPE_ID};
use crate::module_config::{or_warn, ConfigKey, ConfigReader};

pub(super) const MAX_FRAMES: ConfigKey = ConfigKey::int::<usize>("max_frames");
pub(super) const MAX_DURATION: ConfigKey = ConfigKey::float("max_duration");

/// Shared handle type used by [`AudioFileSink`] on wasm targets.
pub(super) type SharedHandle = Arc<MemoryRecording>;

/// The sink's config, checked without allocating its buffer.
pub(super) struct MemorySinkConfig {
    max_frames: usize,
    soft_clip: bool,
    monitor: bool,
}

impl MemorySinkConfig {
    pub(super) fn read(
        config: &serde_json::Value,
        sample_rate: u32,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        Ok(Self {
            max_frames: max_frames(&reader, sample_rate)?,
            soft_clip: or_warn(reader.boolean(&SOFT_CLIP)).unwrap_or(true),
            monitor: or_warn(reader.boolean(&MONITOR)).unwrap_or(false),
        })
    }
}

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

/// The longest recording the config allows, in frames.
fn max_frames(
    reader: &ConfigReader,
    sample_rate: u32,
) -> Result<usize, Box<dyn std::error::Error>> {
    if let Some(max_frames) = reader.int::<usize>(&MAX_FRAMES)? {
        if max_frames > 0 {
            return Ok(max_frames);
        }
        return Err("audio_file_sink max_frames must be greater than zero".into());
    }

    if let Some(max_duration) = reader.float(&MAX_DURATION)? {
        if max_duration > 0.0 {
            return Ok((f64::from(max_duration) * f64::from(sample_rate)).ceil() as usize);
        }
        return Err("audio_file_sink max_duration must be greater than zero".into());
    }

    Err("audio_file_sink on wasm requires config.max_frames or config.max_duration".into())
}

impl AudioFileSink {
    /// A sink recording up to `max_frames` frames in memory, and the handle
    /// that reads them. Refuses a `max_frames` of zero.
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
