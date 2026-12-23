//! Native (non-wasm) backend for [`AudioFileSink`].
//!
//! Audio frames are handed off from the audio thread through a lock-free ring
//! and drained by a background writer thread. WAV is streamed incrementally;
//! FLAC accumulates the full stream and encodes it on finalize (the encoder is
//! batch-oriented). All file I/O happens on the writer thread, never the audio
//! thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{AudioFileSink, AudioFileSinkHandle, MONITOR, SOFT_CLIP, TYPE_ID};
use crate::module_config::{or_warn, ConfigKey, ConfigReader};
use crate::stereo_frame_ring::StereoFrameRing;

mod file;
#[cfg(test)]
mod tests;

use file::Destination;
pub use file::OutputFormat;

pub(super) const PATH: ConfigKey = ConfigKey::text("path");
const DEFAULT_BUFFER_FRAMES: usize = 65_536;
pub(super) const BUFFER_FRAMES: ConfigKey = ConfigKey::int::<usize>("buffer_frames");
const NO_BUFFER: &str = "audio_file_sink buffer_frames must be greater than zero";

/// Shared handle type used by [`AudioFileSink`] on native targets.
pub(super) type SharedHandle = Arc<NativeAudioFileSinkShared>;

/// The sink's config, checked without opening its destination.
pub(super) struct FileSinkConfig<'a> {
    path: &'a str,
    buffer_frames: usize,
    soft_clip: bool,
    monitor: bool,
}

impl<'a> FileSinkConfig<'a> {
    pub(super) fn read(config: &'a serde_json::Value) -> Result<Self, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let path = reader
            .text(&PATH)?
            .ok_or("audio_file_sink requires config.path")?;
        let buffer_frames = reader
            .int::<usize>(&BUFFER_FRAMES)?
            .unwrap_or(DEFAULT_BUFFER_FRAMES);
        if buffer_frames == 0 {
            return Err(NO_BUFFER.into());
        }
        Ok(Self {
            path,
            buffer_frames,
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
    let config = FileSinkConfig::read(config)?;
    AudioFileSink::new(
        config.path.into(),
        OutputFormat::from_path(config.path),
        sample_rate,
        config.soft_clip,
        config.monitor,
        config.buffer_frames,
    )
}

impl AudioFileSink {
    /// A sink that records to `path` as `format`, and its handle. Refuses a
    /// path that cannot be written, but creates the file only once the sink
    /// first processes audio. `buffer_frames` is how many frames may wait for
    /// the writer thread before new ones are dropped. Control thread.
    pub fn new(
        path: PathBuf,
        format: OutputFormat,
        sample_rate: u32,
        soft_clip: bool,
        monitor: bool,
        buffer_frames: usize,
    ) -> Result<(Self, AudioFileSinkHandle), Box<dyn std::error::Error>> {
        if buffer_frames == 0 {
            return Err(NO_BUFFER.into());
        }

        let destination = Destination {
            path,
            format,
            sample_rate,
        };
        destination.check()?;

        let shared = Arc::new(NativeAudioFileSinkShared {
            ring: StereoFrameRing::new(buffer_frames),
            activated: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            error: Mutex::new(None),
            frames_written: AtomicUsize::new(0),
            join_handle: Mutex::new(None),
            #[cfg(test)]
            after_activation_check: Mutex::new(None),
        });

        let worker_shared = shared.clone();
        let join_handle = thread::spawn(move || write_worker(worker_shared, destination));
        *shared.join_handle.lock().unwrap() = Some(join_handle);

        Ok(Self::from_shared(shared, soft_clip, monitor))
    }
}

/// What the audio thread, the writer thread and the host handle share.
pub(super) struct NativeAudioFileSinkShared {
    ring: StereoFrameRing,
    /// Set by the audio thread on the sink's first block.
    activated: AtomicBool,
    stopping: AtomicBool,
    /// Why the recording failed, if it did. Writer and control threads only.
    error: Mutex<Option<String>>,
    frames_written: AtomicUsize,
    join_handle: Mutex<Option<JoinHandle<()>>>,
    /// Test-only: run by the writer thread on every pass, between the
    /// activation check and the drain, with its file if open. A test parks
    /// the writer here to hold a pass open at an exact point, or swaps the
    /// file for one that fails.
    #[cfg(test)]
    after_activation_check: Mutex<Option<PassHook>>,
}

#[cfg(test)]
type PassHook = Box<dyn FnMut(&mut Option<file::FileWriter>) + Send>;

impl NativeAudioFileSinkShared {
    #[inline]
    pub(super) fn push(&self, left: f32, right: f32) {
        self.ring.push(left, right);
    }

    /// Marks the sink as recording, so the writer thread opens its file.
    #[inline]
    pub(super) fn activate(&self) {
        self.activated.store(true, Ordering::Release);
    }

    #[inline]
    pub(super) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    pub(super) fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    /// Signals the writer thread to finish and blocks until it has drained the
    /// ring and finalized the file.
    pub(super) fn finish(&self) {
        self.stop();
        if let Some(join_handle) = self.join_handle.lock().unwrap().take() {
            let _ = join_handle.join();
        }
    }

    pub(super) fn frames_written(&self) -> usize {
        self.frames_written.load(Ordering::Acquire)
    }

    /// Why the recording failed, if it did.
    pub(super) fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }

    /// Records why the recording failed and stops it. The message also goes
    /// to stderr: hosts without the handle (a native render, an FFI caller)
    /// have no other way to learn of it.
    fn fail(&self, error: String) {
        eprintln!("audio_file_sink: {error}");
        self.error.lock().unwrap().get_or_insert(error);
        self.stopping.store(true, Ordering::Release);
    }

    /// Frames lost. Those still waiting when a recording failed are too:
    /// nothing will write them.
    pub(super) fn frames_dropped(&self) -> usize {
        let abandoned = match self.error.lock().unwrap().is_some() {
            true => self.ring.len(),
            false => 0,
        };
        self.ring.dropped() + abandoned
    }
}

fn write_worker(shared: Arc<NativeAudioFileSinkShared>, destination: Destination) {
    let mut writer = None;
    loop {
        // Read before this pass, so a pass that sees the stop also sees the
        // activation and every frame the sink pushed before stopping (it
        // activates, pushes, then stops).
        let stopping = shared.stopping.load(Ordering::Acquire);

        if writer.is_none() && shared.activated.load(Ordering::Acquire) {
            match destination.open() {
                Ok(opened) => writer = Some(opened),
                Err(error) => {
                    shared.fail(format!("{error}; nothing was recorded"));
                    break;
                }
            }
        }

        #[cfg(test)]
        if let Some(hook) = shared.after_activation_check.lock().unwrap().as_mut() {
            hook(&mut writer);
        }

        let mut wrote = false;
        if let Some(writer) = writer.as_mut() {
            while let Some((left, right)) = shared.ring.pop() {
                if let Err(error) = writer.write_frame(left, right) {
                    shared.ring.lose_one();
                    let path = destination.path.display();
                    shared.fail(format!("Failed to write '{path}': {error}"));
                    return;
                }
                shared.frames_written.fetch_add(1, Ordering::Relaxed);
                wrote = true;
            }
        }

        // A sink that never played has no file to finish.
        if stopping {
            break;
        }
        if !wrote {
            thread::sleep(Duration::from_millis(1));
        }
    }

    if let Some(writer) = writer {
        if let Err(error) = writer.finalize() {
            shared.fail(error);
        }
    }
}
