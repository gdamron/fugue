//! Native adapter between [`RtmpSink`] and the shared ffmpeg backend.

use std::sync::Arc;

use crate::streaming::ffmpeg::{FfmpegStreamBackend, FfmpegStreamHandle, FfmpegStreamStats};
use crate::streaming::video::{
    BlackVideoFallback, BlackVideoFallbackHandle, VideoFrameTarget, VideoPlayback,
    VideoPlaybackHandle, VideoRuntime,
};

use super::{RtmpSink, RtmpSinkConfig, RtmpSinkHandle, RtmpSinkStats, TYPE_ID};

/// The stream and its picture, shared by the module and its handle.
#[derive(Clone)]
pub(super) struct SharedHandle {
    stream: FfmpegStreamHandle,
    background_video: Option<VideoPlaybackHandle>,
    black_video_fallback: Option<BlackVideoFallbackHandle>,
}

pub(super) fn build(
    config: &serde_json::Value,
    sample_rate: u32,
) -> Result<(RtmpSink, RtmpSinkHandle), Box<dyn std::error::Error>> {
    let config = RtmpSinkConfig::from_json(TYPE_ID, config, sample_rate)?;
    FfmpegStreamBackend::validate_ffmpeg(&config.ffmpeg_path)?;
    RtmpSink::new_native(config)
}

impl RtmpSink {
    /// Starts streaming as `config` says, returning the module and its
    /// handle. Starts worker threads and an ffmpeg process: control thread.
    pub fn new_native(
        config: RtmpSinkConfig,
    ) -> Result<(Self, RtmpSinkHandle), Box<dyn std::error::Error>> {
        Self::new_native_with_options(config, false, false)
    }

    /// Like [`Self::new_native`], holding the video bitrate constant or
    /// sending black frames until other video arrives, when asked.
    pub(crate) fn new_native_with_options(
        config: RtmpSinkConfig,
        constant_video_bitrate: bool,
        black_video_fallback: bool,
    ) -> Result<(Self, RtmpSinkHandle), Box<dyn std::error::Error>> {
        let stream = FfmpegStreamBackend::start(config.stream_config(constant_video_bitrate))?;
        Self::over_stream(config, stream, black_video_fallback, VideoRuntime::system())
    }

    /// A sink whose stream runs over the recording fake encoder. Its worker
    /// runs on the thread that calls `finish()`.
    #[cfg(test)]
    pub(crate) fn with_fake_stream(
        config: RtmpSinkConfig,
        fake: &crate::streaming::ffmpeg::fake::FakeEncoder,
    ) -> Result<(Self, RtmpSinkHandle, FfmpegStreamHandle), Box<dyn std::error::Error>> {
        assert!(
            config.background_video.is_none(),
            "background video would decode with real ffmpeg: use with_fakes"
        );
        Self::with_fakes(config, fake, false, VideoRuntime::system())
    }

    /// Like [`Self::with_fake_stream`], with its video decoded and paced by
    /// `video` and, when asked, black frames until other video arrives.
    #[cfg(test)]
    pub(crate) fn with_fakes(
        config: RtmpSinkConfig,
        fake: &crate::streaming::ffmpeg::fake::FakeEncoder,
        black_video_fallback: bool,
        video: VideoRuntime,
    ) -> Result<(Self, RtmpSinkHandle, FfmpegStreamHandle), Box<dyn std::error::Error>> {
        let stream = FfmpegStreamBackend::start_on_finish(
            config.stream_config(false),
            Arc::new(fake.clone()),
            crate::streaming::ffmpeg::fake::stop_when_idle,
        );
        let (sink, handle) =
            Self::over_stream(config, stream.clone(), black_video_fallback, video)?;
        Ok((sink, handle, stream))
    }

    fn over_stream(
        config: RtmpSinkConfig,
        stream: FfmpegStreamHandle,
        black_video_fallback: bool,
        video: VideoRuntime,
    ) -> Result<(Self, RtmpSinkHandle), Box<dyn std::error::Error>> {
        let target_stream = stream.clone();
        let target: VideoFrameTarget = Arc::new(move |frame| target_stream.push_video_rgba(frame));
        let background_video = (config.video_playback_config())
            .map(|playback| VideoPlayback::start_with(playback, target.clone(), video.clone()))
            .transpose()
            .inspect_err(|_| stream.finish())?;
        let black_video_fallback = (black_video_fallback && background_video.is_none())
            .then(|| {
                let (width, height, fps) = (config.width, config.height, config.fps);
                BlackVideoFallback::start_with_clock(width, height, fps, target, video.clock)
            })
            .transpose()
            .inspect_err(|_| stream.finish())?;
        let shared = SharedHandle {
            stream,
            background_video,
            black_video_fallback,
        };
        Ok(Self::from_shared(shared, config.soft_clip, config.monitor))
    }
}

impl SharedHandle {
    #[inline]
    pub(super) fn push_audio(&self, left: f32, right: f32) {
        self.stream.push_audio(left, right);
    }

    #[inline]
    pub(super) fn is_stopping(&self) -> bool {
        self.stream.is_stopping()
    }

    pub(super) fn push_video_rgba(&self, frame: &[u8]) -> Result<(), String> {
        self.stream.push_video_rgba(frame)?;
        if let Some(fallback) = &self.black_video_fallback {
            fallback.external_video_started();
        }
        Ok(())
    }

    pub(super) fn background_video(&self) -> Option<&VideoPlaybackHandle> {
        self.background_video.as_ref()
    }

    pub(super) fn stop(&self) {
        if let Some(background_video) = &self.background_video {
            background_video.stop();
        }
        if let Some(fallback) = &self.black_video_fallback {
            fallback.stop();
        }
        self.stream.stop();
    }

    pub(super) fn finish(&self) {
        if let Some(background_video) = &self.background_video {
            background_video.finish();
        }
        if let Some(fallback) = &self.black_video_fallback {
            fallback.finish();
        }
        self.stream.finish();
    }

    pub(super) fn stats(&self) -> FfmpegStreamStats {
        let mut stats = self.stream.stats();
        if stats.last_error.is_none() {
            stats.last_error = self
                .background_video
                .as_ref()
                .and_then(|video| video.stats().last_error);
        }
        if stats.last_error.is_none() {
            stats.last_error = self
                .black_video_fallback
                .as_ref()
                .and_then(BlackVideoFallbackHandle::last_error);
        }
        stats
    }
}

impl From<FfmpegStreamStats> for RtmpSinkStats {
    fn from(stats: FfmpegStreamStats) -> Self {
        Self {
            audio_frames_sent: stats.audio_frames_sent,
            audio_frames_dropped: stats.audio_frames_dropped,
            video_frames_sent: stats.video_frames_sent,
            video_frames_dropped: stats.video_frames_dropped,
            restarts: stats.restarts,
            last_error: stats.last_error,
        }
    }
}
