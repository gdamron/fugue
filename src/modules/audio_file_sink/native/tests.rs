//! Recording to real files, and holding the writer thread at exact points.

use hound::SampleFormat;

use super::*;
use crate::Module;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_wav_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("fugue-{}-{}.wav", name, nanos))
}

fn temp_flac_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("fugue-{}-{}.flac", name, nanos))
}

#[test]
fn a_sink_dropped_without_playing_never_creates_its_file() {
    let path = temp_wav_path("unplayed");
    let (sink, handle) =
        AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64).unwrap();
    drop(sink);
    handle.finish();
    assert!(!path.exists());
}

#[test]
fn a_sink_creates_its_file_once_it_plays() {
    let path = temp_wav_path("played");
    let (mut sink, handle) =
        AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64).unwrap();
    sink.process(8);
    drop(sink);
    let stats = handle.finish();
    assert!(path.exists());
    assert_eq!(stats.frames_written, 8);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_sink_that_plays_and_stops_mid_pass_records_every_frame() {
    // The writer must not take the stop for "drained" when the sink
    // activates, pushes and stops after the pass checked activation.
    // The hook parks the writer in exactly that window.
    use std::sync::mpsc;

    let path = temp_wav_path("stopped-mid-pass");
    let (mut sink, handle) =
        AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64).unwrap();
    let (parked_tx, parked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let mut parked = false;
    *handle.shared.after_activation_check.lock().unwrap() = Some(Box::new(move |opened| {
        if !opened && !parked {
            parked = true;
            parked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }
    }));

    parked_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the writer reaches a pass that has not seen the activation");
    sink.process(8);
    drop(sink);
    release_tx.send(()).unwrap();

    let stats = handle.finish();
    assert_eq!(stats.frames_written, 8);
    assert!(path.exists());
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_sink_stopped_right_after_playing_records_every_frame() {
    // A free-running smoke test of the same window; the test above
    // reaches it deterministically.
    for attempt in 0..50 {
        let path = temp_wav_path("stopped");
        let (mut sink, handle) =
            AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64).unwrap();
        sink.process(8);
        drop(sink);
        let stats = handle.finish();
        assert_eq!(stats.frames_written, 8, "attempt {attempt}");
        assert!(path.exists(), "attempt {attempt}");
        std::fs::remove_file(&path).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_created_is_reported_through_the_handle() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (mut sink, handle) =
        AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64).unwrap();
    // The folder stops taking new files after the sink was built.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    sink.process(8);
    drop(sink);
    handle.finish();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = handle.error().expect("the file could not be created");
    assert!(error.contains("nothing was recorded"), "{error}");
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn an_existing_file_that_cannot_be_written_is_refused_when_built() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    std::fs::write(&path, b"kept").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    let built = AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64);
    assert!(built.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"kept");
}

#[test]
fn a_destination_in_a_missing_folder_is_refused_when_built() {
    let path = std::env::temp_dir()
        .join("fugue-no-such-folder")
        .join("take.wav");
    let error = AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64)
        .err()
        .expect("the folder does not exist")
        .to_string();
    assert!(error.contains("folder does not exist"), "{error}");
    assert!(!path.exists());
}

fn read_wav(path: &PathBuf) -> (hound::WavSpec, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    let spec = reader.spec();
    let samples = reader
        .samples::<f32>()
        .map(|sample| sample.unwrap())
        .collect();
    (spec, samples)
}

/// Decodes a FLAC file back into normalized f32 samples for assertions.
fn read_flac(path: &PathBuf) -> (u32, u32, Vec<f32>) {
    let mut reader = claxon::FlacReader::open(path).unwrap();
    let info = reader.streaminfo();
    let scale = (1_i64 << (info.bits_per_sample - 1)) as f32;
    let samples = reader
        .samples()
        .map(|sample| sample.unwrap() as f32 / scale)
        .collect();
    (info.channels, info.sample_rate, samples)
}

#[test]
fn writes_stereo_float_wav() {
    let path = temp_wav_path("audio-file-sink");
    let (mut sink, handle) =
        AudioFileSink::new(path.clone(), OutputFormat::Wav, 44_100, false, false, 16).unwrap();

    sink.set_input("audio_left", 0.25).unwrap();
    sink.set_input("audio_right", -0.5).unwrap();
    sink.process(1);
    sink.set_input("audio_left", 0.0).unwrap();
    sink.set_input("audio_right", 0.0).unwrap();
    sink.set_input("audio", 0.125).unwrap();
    sink.process(1);

    let stats = handle.finish();
    assert_eq!(stats.frames_written, 2);
    assert_eq!(stats.frames_dropped, 0);

    let (spec, samples) = read_wav(&path);
    assert_eq!(spec.channels, 2);
    assert_eq!(spec.sample_rate, 44_100);
    assert_eq!(spec.bits_per_sample, 32);
    assert_eq!(spec.sample_format, SampleFormat::Float);
    assert_eq!(samples, vec![0.25, -0.5, 0.125, 0.125]);

    let _ = std::fs::remove_file(path);
}

#[test]
fn writes_stereo_flac() {
    // FLAC requires a block size of at least 16 frames, so render a short
    // ramp rather than a couple of samples.
    const FRAMES: usize = 64;
    let path = temp_flac_path("audio-file-sink");
    let (mut sink, handle) =
        AudioFileSink::new(path.clone(), OutputFormat::Flac, 44_100, false, false, 1024).unwrap();

    let mut expected = Vec::with_capacity(FRAMES * 2);
    for index in 0..FRAMES {
        let left = index as f32 / 128.0;
        let right = -(index as f32) / 128.0;
        sink.set_input("audio_left", left).unwrap();
        sink.set_input("audio_right", right).unwrap();
        sink.process(1);
        expected.push(left);
        expected.push(right);
    }

    let stats = handle.finish();
    assert_eq!(stats.frames_written, FRAMES);
    assert_eq!(stats.frames_dropped, 0);

    let (channels, sample_rate, samples) = read_flac(&path);
    assert_eq!(channels, 2);
    assert_eq!(sample_rate, 44_100);
    assert_eq!(samples.len(), expected.len());
    for (got, want) in samples.iter().zip(expected.iter()) {
        assert!(
            (got - want).abs() < 1e-4,
            "decoded {} expected {}",
            got,
            want
        );
    }

    let _ = std::fs::remove_file(path);
}

#[test]
fn output_format_from_path_detects_flac() {
    assert_eq!(
        OutputFormat::from_path("/tmp/song.flac"),
        OutputFormat::Flac
    );
    assert_eq!(
        OutputFormat::from_path("/tmp/song.FLAC"),
        OutputFormat::Flac
    );
    assert_eq!(OutputFormat::from_path("/tmp/song.wav"), OutputFormat::Wav);
    assert_eq!(
        OutputFormat::from_path("/tmp/no_extension"),
        OutputFormat::Wav
    );
}
