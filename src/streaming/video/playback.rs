//! Picture-only video playback for native streaming sinks.
//!
//! Decoding, frame allocation, media-clock pacing, and looping all happen on
//! a dedicated worker thread. The audio graph only interacts with the sink's
//! pre-existing audio handoff path.

use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::clock::{wait_on, ClockWaiter, WorkerExit};
use super::decoder::{DecoderProcess, LaunchedDecoder};
use super::{VideoFrameTarget, VideoRuntime};
use crate::streaming::rgba_frame_bytes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VideoPlaybackConfig {
    pub ffmpeg_path: String,
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub autoplay: bool,
    pub loop_enabled: bool,
}

impl VideoPlaybackConfig {
    fn frame_duration(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.fps as f64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VideoPlaybackStats {
    pub frames_emitted: usize,
    pub loops: usize,
    pub last_error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct VideoPlaybackHandle {
    shared: Arc<VideoPlaybackShared>,
}

pub(crate) struct VideoPlayback;

impl VideoPlayback {
    /// Starts playback that decodes and paces with `runtime`.
    pub(crate) fn start_with(
        config: VideoPlaybackConfig,
        target: VideoFrameTarget,
        runtime: VideoRuntime,
    ) -> Result<VideoPlaybackHandle, Box<dyn std::error::Error>> {
        if config.width == 0 || config.height == 0 {
            return Err("background video width and height must be greater than zero".into());
        }
        if config.fps == 0 {
            return Err("background video fps must be greater than zero".into());
        }
        let frame_bytes = rgba_frame_bytes(config.width, config.height)?;
        let metadata = fs::metadata(&config.path).map_err(|err| {
            format!(
                "could not open background video {}: {err}",
                config.path.display()
            )
        })?;
        if !metadata.is_file() {
            return Err(format!(
                "background video path is not a file: {}",
                config.path.display()
            )
            .into());
        }

        let shared = Arc::new(VideoPlaybackShared {
            control: Mutex::new(PlaybackControl {
                playing: config.autoplay,
                loop_enabled: config.loop_enabled,
                restart_generation: 0,
                stopping: false,
            }),
            wake: Condvar::new(),
            child: Mutex::new(None),
            join_handle: Mutex::new(None),
            frames_emitted: AtomicUsize::new(0),
            loops: AtomicUsize::new(0),
            last_error: Mutex::new(None),
            config,
            frame_bytes,
            target,
            runtime: runtime.clone(),
        });
        let waiter: Weak<VideoPlaybackShared> = Arc::downgrade(&shared);
        runtime.clock.on_advance(waiter);

        let worker_shared = shared.clone();
        let join_handle = thread::spawn(move || playback_worker(&worker_shared));
        *shared.join_handle.lock().unwrap() = Some(join_handle);

        Ok(VideoPlaybackHandle { shared })
    }
}

impl VideoPlaybackHandle {
    pub(crate) fn play(&self) {
        let mut control = self.shared.control.lock().unwrap();
        control.playing = true;
        self.shared.wake.notify_all();
    }

    pub(crate) fn pause(&self) {
        let mut control = self.shared.control.lock().unwrap();
        control.playing = false;
        self.shared.wake.notify_all();
    }

    pub(crate) fn restart(&self) {
        let mut control = self.shared.control.lock().unwrap();
        control.restart_generation = control.restart_generation.wrapping_add(1);
        control.playing = true;
        self.shared.wake.notify_all();
        // Under the lock, so the decoder is one started before this restart.
        self.shared.kill_decoder();
    }

    pub(crate) fn set_loop_enabled(&self, enabled: bool) {
        let mut control = self.shared.control.lock().unwrap();
        control.loop_enabled = enabled;
        self.shared.wake.notify_all();
    }

    pub(crate) fn stop(&self) {
        let mut control = self.shared.control.lock().unwrap();
        control.stopping = true;
        self.shared.wake.notify_all();
        self.shared.kill_decoder();
    }

    pub(crate) fn finish(&self) {
        self.stop();
        if let Some(join_handle) = self.shared.join_handle.lock().unwrap().take() {
            let _ = join_handle.join();
        }
    }

    pub(crate) fn stats(&self) -> VideoPlaybackStats {
        VideoPlaybackStats {
            frames_emitted: self.shared.frames_emitted.load(Ordering::Acquire),
            loops: self.shared.loops.load(Ordering::Acquire),
            last_error: self.shared.last_error.lock().unwrap().clone(),
        }
    }
}

pub(super) struct VideoPlaybackShared {
    config: VideoPlaybackConfig,
    frame_bytes: usize,
    target: VideoFrameTarget,
    runtime: VideoRuntime,
    control: Mutex<PlaybackControl>,
    wake: Condvar,
    /// The running decoder. Started and killed under the `control` lock, so a
    /// stop or restart always finds the one it is to end.
    child: Mutex<Option<Box<dyn DecoderProcess>>>,
    join_handle: Mutex<Option<JoinHandle<()>>>,
    frames_emitted: AtomicUsize,
    loops: AtomicUsize,
    last_error: Mutex<Option<String>>,
}

impl ClockWaiter for VideoPlaybackShared {
    fn clock_advanced(&self) {
        let _control = self.control.lock().unwrap();
        self.wake.notify_all();
    }
}

impl VideoPlaybackShared {
    fn kill_decoder(&self) {
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            child.kill();
        }
    }

    fn set_error(&self, error: String) {
        *self.last_error.lock().unwrap() = Some(error);
    }
}

#[derive(Debug)]
struct PlaybackControl {
    playing: bool,
    loop_enabled: bool,
    /// Counts restarts, so a pass over the video can tell it is out of date.
    restart_generation: u64,
    stopping: bool,
}

/// The raw frames a decoder writes.
type Frames = Box<dyn Read + Send>;

fn playback_worker(shared: &VideoPlaybackShared) {
    let _exit = WorkerExit(&*shared.runtime.clock);
    // When the next frame is due. None until the first one has decoded:
    // decoder startup is outside the media timeline.
    let mut next_frame_at = None;

    while let Some((generation, frames)) = start_when_playing(shared) {
        let played =
            frames.and_then(|frames| play_once(shared, frames, generation, &mut next_frame_at));

        let mut control = shared.control.lock().unwrap();
        if control.stopping {
            break;
        }
        if control.restart_generation != generation {
            next_frame_at = None;
            continue;
        }
        if played.is_ok() && control.loop_enabled {
            shared.loops.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        control.playing = false;
        next_frame_at = None;
        if let Err(error) = played {
            shared.set_error(error);
        }
    }
}

/// Waits to be played, then starts a decoder for that restart generation.
/// None once stopped.
fn start_when_playing(shared: &VideoPlaybackShared) -> Option<(u64, Result<Frames, String>)> {
    let mut control = shared.control.lock().unwrap();
    while !control.playing && !control.stopping {
        control = wait_on(&*shared.runtime.clock, &shared.wake, control, None);
    }
    if control.stopping {
        return None;
    }
    let launched = shared.runtime.decoders.launch(&shared.config);
    let frames = launched.map(|LaunchedDecoder { frames, process }| {
        *shared.child.lock().unwrap() = Some(process);
        frames
    });
    Some((control.restart_generation, frames))
}

/// Plays the running decoder's `frames` to their end, and waits for it to
/// exit. A stop or restart ends it early, whatever it then returns.
fn play_once(
    shared: &VideoPlaybackShared,
    mut frames: Frames,
    generation: u64,
    next_frame_at: &mut Option<Instant>,
) -> Result<(), String> {
    let emitted = deliver_frames(shared, &mut *frames, generation, next_frame_at);
    // Closed first: a decoder still writing would never exit.
    drop(frames);
    let child = shared.child.lock().unwrap().take();
    let status = child.and_then(|mut child| child.wait());
    let emitted = emitted?;
    if let Some(Err(status)) = status {
        return Err(format!(
            "background video decoder exited with status: {status}"
        ));
    }
    if emitted == 0 {
        // Looping a video with no frames would relaunch the decoder as fast
        // as it can exit.
        return Err("background video decoder produced no frames".to_string());
    }
    Ok(())
}

/// Delivers each frame as it falls due, until the last or a stop or restart.
/// Returns how many it delivered.
fn deliver_frames(
    shared: &VideoPlaybackShared,
    frames: &mut dyn Read,
    generation: u64,
    next_frame_at: &mut Option<Instant>,
) -> Result<usize, String> {
    let mut frame = vec![0; shared.frame_bytes];
    let mut emitted = 0;
    while read_frame(frames, &mut frame)
        .map_err(|err| format!("background video decoder produced an incomplete frame: {err}"))?
    {
        let due = next_frame_at.get_or_insert_with(|| shared.runtime.clock.now());
        if !wait_until_due(shared, generation, due) {
            break;
        }
        if let Err(err) = (shared.target)(&frame) {
            shared.set_error(format!("could not deliver background video frame: {err}"));
        }
        shared.frames_emitted.fetch_add(1, Ordering::Relaxed);
        emitted += 1;
        // Advance from the media deadline so decoding and delivery overhead
        // does not lower the effective frame rate over time.
        *due += shared.config.frame_duration();
    }
    Ok(emitted)
}

/// Fills `frame` from `reader`; false at the end of the video.
fn read_frame(reader: &mut dyn Read, frame: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < frame.len() {
        match reader.read(&mut frame[filled..])? {
            0 if filled == 0 => return Ok(false),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("expected {} bytes, received {filled}", frame.len()),
                ))
            }
            count => filled += count,
        }
    }
    Ok(true)
}

/// Waits for `due`, which a pause moves to the moment it ends. False when a
/// stop or restart comes first.
fn wait_until_due(shared: &VideoPlaybackShared, generation: u64, due: &mut Instant) -> bool {
    let clock = &*shared.runtime.clock;
    let mut control = shared.control.lock().unwrap();
    loop {
        if control.stopping || control.restart_generation != generation {
            return false;
        }
        if !control.playing {
            control = wait_on(clock, &shared.wake, control, None);
            *due = clock.now();
        } else if clock.now() >= *due {
            return true;
        } else {
            control = wait_on(clock, &shared.wake, control, Some(*due));
        }
    }
}
