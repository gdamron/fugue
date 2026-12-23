//! A recording kept in memory, for hosts with no filesystem.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use super::{MONITOR, SOFT_CLIP, TYPE_ID};
use crate::module_config::{or_warn, ConfigKey, ConfigReader};

const WAV_HEADER_LEN: usize = 44;
const WAV_FRAME_BYTES: usize = 8;
/// A WAV file says its length in 32 bits, 36 bytes of its header included.
const WAV_MAX_FRAMES: usize = (u32::MAX as usize - 36) / WAV_FRAME_BYTES;

pub(super) const MAX_FRAMES: ConfigKey = ConfigKey::int::<usize>("max_frames");
pub(super) const MAX_DURATION: ConfigKey = ConfigKey::float("max_duration");

/// The sink's config, checked without allocating its buffer.
pub(super) struct MemorySinkConfig {
    pub(super) max_frames: usize,
    pub(super) soft_clip: bool,
    pub(super) monitor: bool,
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

/// The longest recording the config allows, in frames; refused past what a
/// WAV file can say it holds.
fn max_frames(
    reader: &ConfigReader,
    sample_rate: u32,
) -> Result<usize, Box<dyn std::error::Error>> {
    let (key, frames) = if let Some(max_frames) = reader.int::<usize>(&MAX_FRAMES)? {
        (MAX_FRAMES, max_frames)
    } else if let Some(max_duration) = reader.float(&MAX_DURATION)? {
        let frames = f64::from(max_duration) * f64::from(sample_rate);
        (MAX_DURATION, frames.ceil() as usize)
    } else {
        let missing = "audio_file_sink on wasm requires config.max_frames or config.max_duration";
        return Err(missing.into());
    };
    match frames {
        0 => Err(format!("audio_file_sink {} must be greater than zero", key.key).into()),
        1..=WAV_MAX_FRAMES => Ok(frames),
        _ => Err(format!(
            "audio_file_sink {} is longer than a WAV file holds",
            key.key
        )
        .into()),
    }
}

/// The recording, written by the sink and read through its handle.
pub(super) struct MemoryRecording {
    /// Interleaved stereo samples, as `f32` bits.
    samples: Box<[AtomicU32]>,
    sample_rate: u32,
    pub(super) stopping: AtomicBool,
    finalized: AtomicBool,
    frames_written: AtomicUsize,
    frames_dropped: AtomicUsize,
}

impl MemoryRecording {
    /// Room for `max_frames` frames, which must be more than zero and fit in
    /// memory.
    pub(super) fn new(max_frames: usize, sample_rate: u32) -> Result<Self, String> {
        if max_frames == 0 {
            return Err("audio_file_sink max_frames must be greater than zero".into());
        }
        let count = max_frames.saturating_mul(2);
        let mut samples = Vec::new();
        (samples.try_reserve_exact(count))
            .map_err(|_| format!("audio_file_sink has no memory for {max_frames} frames"))?;
        samples.extend((0..count).map(|_| AtomicU32::new(0)));
        Ok(Self {
            samples: samples.into_boxed_slice(),
            sample_rate,
            stopping: AtomicBool::new(false),
            finalized: AtomicBool::new(false),
            frames_written: AtomicUsize::new(0),
            frames_dropped: AtomicUsize::new(0),
        })
    }

    /// Keeps one frame, or counts it dropped when there is no room or the
    /// recording is finished.
    pub(super) fn push(&self, left: f32, right: f32) {
        let frame = self.frames_written.load(Ordering::Relaxed);
        let slots = self.samples.get(frame * 2..frame * 2 + 2);
        let Some([left_slot, right_slot]) =
            slots.filter(|_| !self.finalized.load(Ordering::Acquire))
        else {
            self.frames_dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        left_slot.store(left.to_bits(), Ordering::Relaxed);
        right_slot.store(right.to_bits(), Ordering::Relaxed);
        self.frames_written.store(frame + 1, Ordering::Release);
    }

    pub(super) fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    /// Ends the recording: no later frame is kept.
    pub(super) fn finish(&self) {
        self.stop();
        self.finalized.store(true, Ordering::Release);
    }

    pub(super) fn frames_written(&self) -> usize {
        self.frames_written.load(Ordering::Acquire)
    }

    pub(super) fn frames_dropped(&self) -> usize {
        self.frames_dropped.load(Ordering::Acquire)
    }

    /// The recording as a 32-bit float WAV file, once finished.
    pub(super) fn wav_bytes(&self) -> Result<Vec<u8>, String> {
        if !self.finalized.load(Ordering::Acquire) {
            return Err("audio_file_sink must be finished before reading WAV bytes".to_string());
        }

        let samples = &self.samples[..self.frames_written() * 2];
        let data = samples
            .iter()
            .flat_map(|sample| sample.load(Ordering::Relaxed).to_le_bytes());
        let mut wav = Vec::with_capacity(WAV_HEADER_LEN + samples.len() * 4);
        wav.extend(wav_header(self.sample_rate, samples.len() * 4));
        wav.extend(data);
        Ok(wav)
    }
}

fn wav_header(sample_rate: u32, data_bytes: usize) -> [u8; WAV_HEADER_LEN] {
    let mut header = [0; WAV_HEADER_LEN];
    let riff_size = 36_u32.saturating_add(data_bytes as u32);

    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16_u32.to_le_bytes());
    header[20..22].copy_from_slice(&3_u16.to_le_bytes());
    header[22..24].copy_from_slice(&2_u16.to_le_bytes());
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&(sample_rate * WAV_FRAME_BYTES as u32).to_le_bytes());
    header[32..34].copy_from_slice(&(WAV_FRAME_BYTES as u16).to_le_bytes());
    header[34..36].copy_from_slice(&32_u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&(data_bytes as u32).to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_recording_longer_than_can_be_held_is_refused() {
        let read = |config| MemorySinkConfig::read(&config, 48_000);
        let config = read(json!({ "max_duration": 0.5, "monitor": true })).unwrap();
        assert_eq!(
            (config.max_frames, config.soft_clip, config.monitor),
            (24_000, true, true)
        );
        assert_eq!(read(json!({ "max_frames": 7 })).unwrap().max_frames, 7);
        for (key, value) in [
            ("max_duration", json!(1e30)),
            ("max_frames", json!(1_u64 << 40)),
        ] {
            for refused in [value, json!(0)] {
                let error = read(json!({ key: refused })).err().unwrap().to_string();
                assert!(error.contains(key), "{error}");
            }
        }
        assert!(read(json!({ "max_duration": -1 })).is_err());
        assert!(read(json!({})).is_err());
        assert!(MemoryRecording::new(usize::MAX, 48_000).is_err());
    }

    #[test]
    fn a_finished_recording_reads_as_a_stereo_float_wav() {
        let recording = MemoryRecording::new(4, 44_100).unwrap();
        recording.push(0.25, -0.5);
        recording.push(0.125, 1.0);
        assert!(recording.wav_bytes().is_err(), "not finished yet");
        recording.finish();

        let wav = recording.wav_bytes().unwrap();
        let mut reader = hound::WavReader::new(wav.as_slice()).unwrap();
        let spec = reader.spec();
        assert_eq!((spec.channels, spec.sample_rate), (2, 44_100));
        let samples: Vec<f32> = reader.samples().map(Result::unwrap).collect();
        assert_eq!(samples, [0.25, -0.5, 0.125, 1.0]);
    }

    #[test]
    fn frames_past_the_end_are_counted_as_dropped() {
        let recording = MemoryRecording::new(1, 44_100).unwrap();
        recording.push(0.25, 0.25);
        recording.push(0.5, 0.5);
        assert_eq!(
            (recording.frames_written(), recording.frames_dropped()),
            (1, 1)
        );

        let finished = MemoryRecording::new(2, 44_100).unwrap();
        finished.finish();
        finished.push(0.5, 0.5);
        assert_eq!(
            (finished.frames_written(), finished.frames_dropped()),
            (0, 1)
        );
        assert!(MemoryRecording::new(0, 44_100).is_err());
    }
}
