//! Recording to real files, and holding the writer thread at exact points.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::mpsc;

use hound::{SampleFormat, WavSpec, WavWriter};

use super::file::FileWriter;
use super::*;
use crate::test_support::WAIT_TIMEOUT;
use crate::Module;

/// A soft-clipping, unmonitored WAV sink recording to `path`.
fn wav_sink(path: &Path, buffer_frames: usize) -> (AudioFileSink, AudioFileSinkHandle) {
    let format = OutputFormat::Wav;
    AudioFileSink::new(path.into(), format, 48_000, true, false, buffer_frames).unwrap()
}

/// Parks `handle`'s writer thread on its first pass, before it opens its
/// file, and returns the sender that lets it go.
fn park_writer(handle: &AudioFileSinkHandle) -> mpsc::Sender<()> {
    let (parked_tx, parked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let mut parked = false;
    *handle.shared.after_activation_check.lock().unwrap() = Some(Box::new(move |file| {
        if file.is_none() && !parked {
            parked = true;
            parked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }
    }));
    parked_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("the writer reaches a pass that has not seen the activation");
    release_tx
}

#[test]
fn a_sink_dropped_without_playing_never_creates_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (sink, handle) = wav_sink(&path, 64);
    drop(sink);
    handle.finish();
    assert!(!path.exists());
}

#[test]
fn a_sink_creates_its_file_once_it_plays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (mut sink, handle) = wav_sink(&path, 64);
    sink.process(8);
    drop(sink);
    let stats = handle.finish();
    assert!(path.exists());
    assert_eq!(stats.frames_written, 8);
}

#[test]
fn a_sink_that_plays_and_stops_mid_pass_records_every_frame() {
    // The writer must not take the stop for "drained" when the sink
    // activates, pushes and stops after the pass checked activation.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (mut sink, handle) = wav_sink(&path, 64);
    let release = park_writer(&handle);
    sink.process(8);
    drop(sink);
    release.send(()).unwrap();

    assert_eq!(handle.finish().frames_written, 8);
    assert!(path.exists());
}

#[test]
fn frames_that_find_the_ring_full_are_dropped_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (mut sink, handle) = wav_sink(&path, 8);
    let release = park_writer(&handle);
    sink.process(10);
    release.send(()).unwrap();

    let stats = handle.finish();
    assert_eq!((stats.frames_written, stats.frames_dropped), (8, 2));
    assert_eq!(handle.error(), None);
    assert_eq!(read_wav(&path).1.len(), 16);
}

#[test]
fn a_write_that_fails_ends_the_recording_and_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (mut sink, handle) = wav_sink(&path, 4_096);
    let mut swapped = false;
    *handle.shared.after_activation_check.lock().unwrap() = Some(Box::new(move |file| {
        // Once: a fresh writer each pass might never fill its buffer.
        if file.is_some() && !swapped {
            swapped = true;
            *file = Some(read_only_writer());
        }
    }));
    sink.process(1_000);

    let stats = handle.finish();
    assert!(stats.frames_dropped > 0, "{stats:?}");
    assert_eq!(stats.frames_written + stats.frames_dropped, 1_000);
    let error = handle.error().expect("the write failed");
    assert!(error.starts_with("Failed to write '"), "{error}");
    assert!(error.contains("take.wav"), "{error}");
}

/// A writer whose file takes no writes, so it fails once its buffer fills.
fn read_only_writer() -> FileWriter {
    let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    let spec = WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let buffer = BufWriter::with_capacity(1_024, file);
    FileWriter::Wav(WavWriter::new(buffer, spec).unwrap())
}

/// A path made read-only until dropped, or `None` where this user writes
/// anything.
#[cfg(unix)]
struct ReadOnly<'a>(&'a Path, std::fs::Permissions);

#[cfg(unix)]
impl<'a> ReadOnly<'a> {
    fn make(path: &'a Path) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        let before = std::fs::metadata(path).unwrap().permissions();
        let mode = before.mode() & !0o222;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let made = Self(path, before);
        let writable = match path.is_dir() {
            true => std::fs::write(path.join("probe"), b"").is_ok(),
            false => std::fs::OpenOptions::new().write(true).open(path).is_ok(),
        };
        (!writable).then_some(made)
    }
}

#[cfg(unix)]
impl Drop for ReadOnly<'_> {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.0, self.1.clone());
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_created_is_reported_through_the_handle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let (mut sink, handle) = wav_sink(&path, 64);
    // The folder stops taking new files after the sink was built.
    let Some(_read_only) = ReadOnly::make(dir.path()) else {
        return;
    };
    sink.process(8);
    drop(sink);
    assert_eq!(handle.finish().frames_dropped, 8);
    let error = handle.error().expect("the file could not be created");
    assert!(error.contains("nothing was recorded"), "{error}");
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn an_existing_file_that_cannot_be_written_is_refused_when_built() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    std::fs::write(&path, b"kept").unwrap();
    let Some(_read_only) = ReadOnly::make(&path) else {
        return;
    };
    let built = AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64);
    assert!(built.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"kept");
}

#[test]
fn a_destination_in_a_missing_folder_is_refused_when_built() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("no-such-folder").join("take.wav");
    let error = AudioFileSink::new(path.clone(), OutputFormat::Wav, 48_000, true, false, 64)
        .err()
        .expect("the folder does not exist")
        .to_string();
    assert!(error.contains("folder does not exist"), "{error}");
    assert!(!path.exists());
}

fn read_wav(path: &Path) -> (hound::WavSpec, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    let spec = reader.spec();
    let samples = reader
        .samples::<f32>()
        .map(|sample| sample.unwrap())
        .collect();
    (spec, samples)
}

/// Decodes a FLAC file back into normalized f32 samples for assertions.
fn read_flac(path: &Path) -> (u32, u32, Vec<f32>) {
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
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
}

#[test]
fn writes_stereo_flac() {
    // FLAC requires a block size of at least 16 frames, so render a short
    // ramp rather than a couple of samples.
    const FRAMES: usize = 64;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.flac");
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
