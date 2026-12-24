//! WAV files for tests of the modules that play them.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use hound::{Sample, SampleFormat, WavSpec, WavWriter};

/// Files of 16-bit integers.
pub(crate) fn int16(channels: u16, sample_rate: u32) -> WavSpec {
    WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    }
}

/// Files of 32-bit floats.
pub(crate) fn float(channels: u16, sample_rate: u32) -> WavSpec {
    WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    }
}

/// `level`, held to -1 to 1, as a 16-bit sample.
pub(crate) fn as_i16(level: f32) -> i16 {
    (level.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
}

/// A WAV file in memory holding `samples`, interleaved.
pub(crate) fn bytes<S: Sample>(spec: WavSpec, samples: impl IntoIterator<Item = S>) -> Vec<u8> {
    let mut file = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(&mut file, spec).unwrap();
    for sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    file.into_inner()
}

/// Writes [`bytes`] to `path`.
pub(crate) fn write<S: Sample>(path: &Path, spec: WavSpec, samples: impl IntoIterator<Item = S>) {
    std::fs::write(path, bytes(spec, samples)).unwrap();
}

/// A path no other test, or run, uses: the sample cache is keyed by path,
/// so a reused one could play another test's sample.
pub(crate) fn unique_path(extension: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("fugue-test-{nanos}-{count}.{extension}"))
}

/// A mono 44.1 kHz WAV holding exactly `levels` as its frames.
pub(crate) fn write_levels_wav(levels: &[f32]) -> PathBuf {
    let path = unique_path("wav");
    write(&path, int16(1, 44_100), levels.iter().copied().map(as_i16));
    path
}

/// A mono 44.1 kHz WAV whose every frame has amplitude `level`.
pub(crate) fn write_level_wav(level: f32, frames: usize) -> PathBuf {
    write_levels_wav(&vec![level; frames])
}
