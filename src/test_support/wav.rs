//! WAV files for tests of the modules that play them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A path no other test, or run, uses: the sample cache is keyed by path,
/// so a reused one could play another test's sample.
fn unique_path() -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("fugue-test-{nanos}-{count}.wav"))
}

/// A mono 44.1 kHz WAV holding exactly `levels` as its frames.
pub(crate) fn write_levels_wav(levels: &[f32]) -> PathBuf {
    let path = unique_path();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for level in levels {
        writer
            .write_sample((level.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            .unwrap();
    }
    writer.finalize().unwrap();
    path
}

/// A mono 44.1 kHz WAV whose every frame has amplitude `level`.
pub(crate) fn write_level_wav(level: f32, frames: usize) -> PathBuf {
    write_levels_wav(&vec![level; frames])
}
