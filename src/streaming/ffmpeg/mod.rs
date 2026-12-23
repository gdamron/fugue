//! Reusable native ffmpeg audio/video streaming backend.
//!
//! The backend owns the raw audio/video queues, the worker that feeds encoder
//! sessions and restarts them, and diagnostics. Module adapters are
//! responsible for graph ports, module-specific config parsing, and any
//! user-facing controls.
//!
//! Files: `video_queue` holds the video frames waiting to be sent, `worker` the
//! session loop and the encoder session seam, `process` the ffmpeg process
//! adapter, and `command` its command line.

use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

mod command;
#[cfg(test)]
pub(crate) mod fake;
mod process;
#[cfg(test)]
mod tests;
mod video_queue;
mod worker;

use super::rgba_frame_bytes;
use crate::modules::{RtmpSinkConfig, RtmpSinkStats};
use crate::stereo_frame_ring::StereoFrameRing;
use video_queue::VideoFrameQueue;
#[cfg(test)]
pub(crate) use worker::{Pause, SessionStarter};

const STDERR_TAIL_BYTES: usize = 16 * 1024;

pub(crate) type FfmpegStreamHandle = Arc<FfmpegStreamBackend>;

/// One stream: what the audio thread, the ffmpeg worker and the video sources
/// share.
pub(crate) struct FfmpegStreamBackend {
    config: RtmpSinkConfig,
    /// Whether the encoder holds its video bitrate constant.
    constant_video_bitrate: bool,
    /// The bytes in one video frame.
    frame_bytes: usize,
    audio_ring: StereoFrameRing,
    video_queue: Mutex<VideoFrameQueue>,
    stopping: AtomicBool,
    audio_frames_sent: AtomicUsize,
    video_frames_sent: AtomicUsize,
    restarts: AtomicUsize,
    last_error: Mutex<Option<String>>,
    stderr_tail: Mutex<VecDeque<u8>>,
    worker: Mutex<Option<WorkerSlot>>,
}

/// Where the worker runs.
enum WorkerSlot {
    /// On its own thread, joined by `finish()`.
    Thread(JoinHandle<()>),
    /// On the thread that calls `finish()`, for tests.
    #[cfg(test)]
    OnFinish(Box<dyn FnOnce() + Send>),
}

impl FfmpegStreamBackend {
    pub(crate) fn start(
        config: RtmpSinkConfig,
        constant_video_bitrate: bool,
    ) -> Result<FfmpegStreamHandle, Box<dyn std::error::Error>> {
        let shared = Self::new(config, constant_video_bitrate)?;
        let worker_shared = shared.clone();
        let join_handle = thread::spawn(move || {
            worker::worker(&worker_shared, &process::ProcessStarter, &mut |_, pause| {
                thread::sleep(pause.duration())
            })
        });
        *shared.worker.lock().unwrap() = Some(WorkerSlot::Thread(join_handle));

        Ok(shared)
    }

    /// A stream whose worker runs on the thread that calls `finish()`, over
    /// sessions from `starter`, waiting through `pause`.
    #[cfg(test)]
    pub(crate) fn start_on_finish(
        config: RtmpSinkConfig,
        starter: Arc<dyn SessionStarter>,
        mut pause: impl FnMut(&FfmpegStreamBackend, Pause) + Send + 'static,
    ) -> FfmpegStreamHandle {
        let shared = Self::new(config, false).expect("a config that can stream");
        let weak = Arc::downgrade(&shared);
        let run = move || {
            if let Some(shared) = weak.upgrade() {
                worker::worker(&shared, starter.as_ref(), &mut pause);
            }
        };
        *shared.worker.lock().unwrap() = Some(WorkerSlot::OnFinish(Box::new(run)));
        shared
    }

    fn new(
        config: RtmpSinkConfig,
        constant_video_bitrate: bool,
    ) -> Result<FfmpegStreamHandle, String> {
        let frame_bytes = rgba_frame_bytes(config.width, config.height)?;
        let video_queue = VideoFrameQueue::new(config.video_queue_frames, frame_bytes);
        Ok(Arc::new(Self {
            audio_ring: StereoFrameRing::new(config.buffer_frames),
            video_queue: Mutex::new(video_queue),
            config,
            constant_video_bitrate,
            frame_bytes,
            stopping: AtomicBool::new(false),
            audio_frames_sent: AtomicUsize::new(0),
            video_frames_sent: AtomicUsize::new(0),
            restarts: AtomicUsize::new(0),
            last_error: Mutex::new(None),
            stderr_tail: Mutex::new(VecDeque::with_capacity(STDERR_TAIL_BYTES)),
            worker: Mutex::new(None),
        }))
    }

    /// Refuses an ffmpeg that does not run, by asking its version.
    pub(crate) fn validate_ffmpeg(path: &str) -> Result<(), Box<dyn std::error::Error>> {
        let mut probe = Command::new(path);
        (probe.arg("-version"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match crate::child_process::spawn(&mut probe).and_then(|mut probe| probe.wait()) {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("ffmpeg probe failed with status: {status}").into()),
            Err(err) => Err(format!("streaming requires ffmpeg in PATH: {err}").into()),
        }
    }

    #[inline]
    pub(crate) fn push_audio(&self, left: f32, right: f32) {
        self.audio_ring.push(left, right);
    }

    #[inline]
    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    pub(crate) fn push_video_rgba(&self, frame: &[u8]) -> Result<(), String> {
        let mut queue = self.video_queue.lock().unwrap();
        queue.push(frame)
    }

    pub(crate) fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    pub(crate) fn finish(&self) {
        self.stop();
        let worker = self.worker.lock().unwrap().take();
        match worker {
            Some(WorkerSlot::Thread(join_handle)) => {
                let _ = join_handle.join();
            }
            #[cfg(test)]
            Some(WorkerSlot::OnFinish(run)) => run(),
            None => {}
        }
    }

    /// Runs a `start_on_finish` worker now, without stopping first.
    #[cfg(test)]
    pub(crate) fn run_worker(&self) {
        let worker = self.worker.lock().unwrap().take();
        if let Some(WorkerSlot::OnFinish(run)) = worker {
            run();
        }
    }

    /// Whether no audio frame is waiting to be sent.
    #[cfg(test)]
    pub(crate) fn audio_ring_is_empty(&self) -> bool {
        self.audio_ring.is_empty()
    }

    pub(crate) fn stats(&self) -> RtmpSinkStats {
        RtmpSinkStats {
            audio_frames_sent: self.audio_frames_sent.load(Ordering::Acquire),
            audio_frames_dropped: self.audio_ring.dropped(),
            video_frames_sent: self.video_frames_sent.load(Ordering::Acquire),
            video_frames_dropped: self.video_queue.lock().unwrap().dropped,
            restarts: self.restarts.load(Ordering::Acquire),
            last_error: self.last_error.lock().unwrap().clone(),
        }
    }

    fn set_error(&self, error: impl Into<String>) {
        let error = redact_stream_url(error.into(), &self.config.url);
        eprintln!("ffmpeg stream error: {error}");
        *self.last_error.lock().unwrap() = Some(error);
    }

    fn append_stderr(&self, bytes: &[u8]) {
        let mut tail = self.stderr_tail.lock().unwrap();
        for byte in bytes {
            if tail.len() == STDERR_TAIL_BYTES {
                tail.pop_front();
            }
            tail.push_back(*byte);
        }
    }

    fn stderr_tail_string(&self) -> Option<String> {
        let mut tail = self.stderr_tail.lock().unwrap();
        if tail.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(tail.make_contiguous()).to_string())
        }
    }
}

fn redact_stream_url(error: String, url: &str) -> String {
    let redacted = error.replace(url, "<redacted-stream-url>");
    let Some((_, stream_key)) = url.rsplit_once('/') else {
        return redacted;
    };
    if stream_key.is_empty() {
        redacted
    } else {
        redacted.replace(stream_key, "<redacted-stream-key>")
    }
}
