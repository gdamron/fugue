//! The production encoder session: an ffmpeg process that reads raw audio and
//! video from two local TCP inputs, with its stderr kept for diagnostics.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, ChildStderr, Stdio};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::worker::{EncoderSession, SessionOutcome, SessionStarter};
use super::{redact_stream_url, FfmpegStreamBackend};
use crate::streaming::FfmpegCommandSpec;

/// How long ffmpeg may take over a step before it is given up on.
#[derive(Clone, Copy)]
struct Limits {
    /// To open both inputs once started.
    connect: Duration,
    /// To exit once its inputs close.
    exit: Duration,
}

const LIMITS: Limits = Limits {
    connect: Duration::from_secs(5),
    exit: Duration::from_secs(2),
};

/// Starts each session as an ffmpeg process.
pub(super) struct ProcessStarter;

impl SessionStarter for ProcessStarter {
    fn start(&self, shared: &Arc<FfmpegStreamBackend>) -> Result<Box<dyn EncoderSession>, String> {
        Ok(Box::new(start_session(shared.clone())?))
    }
}

struct FfmpegSession {
    shared: Arc<FfmpegStreamBackend>,
    child: Child,
    audio: TcpStream,
    video: TcpStream,
    stderr_reader: Option<JoinHandle<()>>,
    /// See [`Limits::exit`].
    exit_limit: Duration,
}

impl EncoderSession for FfmpegSession {
    fn check_exit(&mut self) -> Option<SessionOutcome> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(SessionOutcome::UnexpectedExit(exit_message(
                status,
                self.shared.stderr_tail_string(),
            ))),
            Ok(None) => None,
            Err(err) => Some(SessionOutcome::IoError(format!(
                "ffmpeg status check failed: {err}"
            ))),
        }
    }

    fn write_audio(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.audio.write_all(bytes)
    }

    fn write_video(&mut self, frame: &[u8]) -> io::Result<()> {
        self.video.write_all(frame)
    }

    fn close(self: Box<Self>) {
        finish_session(*self);
    }
}

fn start_session(shared: Arc<FfmpegStreamBackend>) -> Result<FfmpegSession, String> {
    let (audio_listener, audio_port) = listen("audio")?;
    let (video_listener, video_port) = listen("video")?;
    let spec = FfmpegCommandSpec::for_ports(
        &shared.config,
        shared.constant_video_bitrate,
        audio_port,
        video_port,
    );

    let mut encoder = spec.command();
    encoder.stdout(Stdio::null()).stderr(Stdio::piped());
    let child = crate::child_process::spawn(&mut encoder)
        .map_err(|err| format!("failed to spawn ffmpeg '{}': {err}", spec.program))?;

    open_session(shared, child, [&audio_listener, &video_listener], LIMITS)
}

/// The session `child` serves once it has opened both inputs; killed if it
/// does not.
fn open_session(
    shared: Arc<FfmpegStreamBackend>,
    mut child: Child,
    listeners: [&TcpListener; 2],
    limits: Limits,
) -> Result<FfmpegSession, String> {
    let stderr_reader = child.stderr.take().map(|stderr| {
        let shared = shared.clone();
        thread::spawn(move || keep_stderr(stderr, &shared))
    });

    match connect_inputs(&mut child, listeners, limits.connect) {
        Ok((audio, video)) => Ok(FfmpegSession {
            shared,
            child,
            audio,
            video,
            stderr_reader,
            exit_limit: limits.exit,
        }),
        Err(err) => {
            // Dropping a child leaves it running beside the next session's.
            let _ = child.kill();
            let _ = child.wait();
            // What it last said is kept before the failure is told.
            if let Some(reader) = stderr_reader {
                let _ = reader.join();
            }
            Err(err)
        }
    }
}

/// A local listener that accepts without waiting, and its port.
fn listen(name: &str) -> Result<(TcpListener, u16), String> {
    let bind = || {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        Ok((listener, port))
    };
    bind().map_err(|err: io::Error| format!("{name} listener failed: {err}"))
}

/// Waits for ffmpeg to open both inputs, then sets them up for writing.
fn connect_inputs(
    child: &mut Child,
    listeners: [&TcpListener; 2],
    limit: Duration,
) -> Result<(TcpStream, TcpStream), String> {
    let (audio, video) = accept_input_streams(child, listeners, limit)?;
    for (name, stream) in [("audio", &audio), ("video", &video)] {
        stream
            .set_nonblocking(false)
            .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(2))))
            .and_then(|()| stream.set_nodelay(true))
            .map_err(|err| format!("{name} stream setup failed: {err}"))?;
    }
    Ok((audio, video))
}

/// Keeps what ffmpeg writes to stderr for diagnostics, and echoes it.
fn keep_stderr(stderr: ChildStderr, shared: &FfmpegStreamBackend) {
    let mut stderr = BufReader::new(stderr);
    let mut line = Vec::with_capacity(1024);
    while stderr
        .read_until(b'\n', &mut line)
        .is_ok_and(|read| read > 0)
    {
        shared.append_stderr(&line);
        let text = String::from_utf8_lossy(&line).into_owned();
        eprint!(
            "ffmpeg stderr: {}",
            redact_stream_url(text, &shared.config.url)
        );
        line.clear();
    }
}

fn accept_input_streams(
    child: &mut Child,
    [audio_listener, video_listener]: [&TcpListener; 2],
    limit: Duration,
) -> Result<(TcpStream, TcpStream), String> {
    let deadline = Instant::now() + limit;
    let mut audio = None;
    let mut video = None;

    while audio.is_none() || video.is_none() {
        if Instant::now() >= deadline {
            return Err("ffmpeg did not connect raw audio/video inputs in time".to_string());
        }

        if audio.is_none() {
            match audio_listener.accept() {
                Ok((stream, _)) => audio = Some(stream),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(err) => return Err(format!("audio accept failed: {err}")),
            }
        }
        if video.is_none() {
            match video_listener.accept() {
                Ok((stream, _)) => video = Some(stream),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(err) => return Err(format!("video accept failed: {err}")),
            }
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(format!("ffmpeg exited before connecting inputs: {status}"));
            }
            Ok(None) => {}
            Err(err) => return Err(format!("ffmpeg status check failed: {err}")),
        }

        thread::sleep(Duration::from_millis(5));
    }

    Ok((audio.unwrap(), video.unwrap()))
}

fn finish_session(mut session: FfmpegSession) {
    drop(session.audio);
    drop(session.video);
    let deadline = Instant::now() + session.exit_limit;
    loop {
        match session.child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = session.child.kill();
                let _ = session.child.wait();
                break;
            }
            Err(_) => break,
        }
    }
    if let Some(reader) = session.stderr_reader.take() {
        let _ = reader.join();
    }
}

/// The error for an encoder that exited on its own, with the tail of what it
/// wrote to stderr.
fn exit_message(status: impl std::fmt::Display, stderr: Option<String>) -> String {
    let mut message = format!("ffmpeg exited unexpectedly: {status}");
    if let Some(stderr) = stderr {
        message.push_str("; stderr: ");
        message.push_str(stderr.trim());
    }
    message
}

#[cfg(test)]
mod tests {
    use super::exit_message;

    /// Stand-in commands for an ffmpeg that misbehaves.
    #[cfg(unix)]
    mod stand_ins {
        use std::net::TcpStream;
        use std::process::{Child, Command};
        use std::time::Duration;

        use super::super::*;
        use crate::streaming::ffmpeg::tests::fake_config;

        /// Longer than any test waits.
        const NEVER: Duration = Duration::from_secs(3_600);

        /// The session `child` serves, its inputs opened first if `connects`.
        fn open(child: Child, connects: bool, limits: Limits) -> Result<FfmpegSession, String> {
            let config = fake_config(8);
            let shared = FfmpegStreamBackend::new(config, false).unwrap();
            let (audio, audio_port) = listen("audio").unwrap();
            let (video, video_port) = listen("video").unwrap();
            let _inputs = connects.then(|| {
                [audio_port, video_port].map(|port| TcpStream::connect(("127.0.0.1", port)))
            });
            open_session(shared, child, [&audio, &video], limits)
        }

        /// A command that takes no notice of its inputs, and its process id.
        fn sleeper() -> (Child, i32) {
            let child = Command::new("sleep").arg("3600").spawn().unwrap();
            let id = child.id() as i32;
            (child, id)
        }

        fn is_running(id: i32) -> bool {
            // SAFETY: signal 0 only asks whether the process exists.
            unsafe { libc::kill(id, 0) == 0 }
        }

        #[test]
        fn a_command_that_exits_at_once_is_reported_without_waiting_for_its_inputs() {
            let child = Command::new("false").spawn().unwrap();
            let limits = Limits {
                connect: NEVER,
                exit: NEVER,
            };
            let error = open(child, false, limits).err().unwrap();
            assert!(
                error.starts_with("ffmpeg exited before connecting inputs"),
                "{error}"
            );
        }

        #[test]
        fn a_command_that_never_opens_its_inputs_is_killed_at_the_limit() {
            let (child, id) = sleeper();
            let limits = Limits {
                connect: Duration::ZERO,
                exit: NEVER,
            };
            let error = open(child, false, limits).err().unwrap();
            assert_eq!(
                error,
                "ffmpeg did not connect raw audio/video inputs in time"
            );
            assert!(!is_running(id));
        }

        #[test]
        fn what_a_command_that_never_opens_its_inputs_says_is_all_kept() {
            // Says more than its reader has read by the time it is killed.
            let mut child = Command::new("sh");
            child.args(["-c", "exec yes no such codec >&2"]);
            let child = child.stderr(Stdio::piped()).spawn().unwrap();
            let shared = FfmpegStreamBackend::new(fake_config(8), false).unwrap();
            let (audio, _) = listen("audio").unwrap();
            let (video, _) = listen("video").unwrap();
            let limits = Limits {
                connect: Duration::from_millis(50),
                exit: NEVER,
            };
            assert!(open_session(shared.clone(), child, [&audio, &video], limits).is_err());
            // The reader, which holds the stream too, has ended.
            assert_eq!(Arc::strong_count(&shared), 1);
        }

        #[test]
        fn a_command_that_ignores_its_closed_inputs_is_killed_at_the_limit() {
            let (child, id) = sleeper();
            let limits = Limits {
                connect: NEVER,
                exit: Duration::ZERO,
            };
            let mut session = open(child, true, limits).unwrap();
            assert!(session.check_exit().is_none());
            Box::new(session).close();
            assert!(!is_running(id));
        }
    }

    #[test]
    fn exit_message_carries_the_trimmed_stderr_tail() {
        assert_eq!(
            exit_message("exit status: 1", Some("  Connection refused\n".to_string())),
            "ffmpeg exited unexpectedly: exit status: 1; stderr: Connection refused"
        );
    }

    #[test]
    fn exit_message_without_stderr_names_only_the_status() {
        assert_eq!(
            exit_message("exit status: 1", None),
            "ffmpeg exited unexpectedly: exit status: 1"
        );
    }
}
