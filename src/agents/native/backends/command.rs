//! Local commands run to their end, or killed.

use std::convert::Infallible;
use std::io::{self, ErrorKind, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::http::{MAX_TEXT_BODY_BYTES, REPLY_TIMEOUT};

/// A started command, killed and waited for when dropped.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What `command` prints, trimmed, once it has read `stdin_payload` and
/// exited. It is killed when `stopped` disconnects, and is held to the limits
/// of a provider's reply.
pub(super) fn run_command(
    command: &str,
    args: &[String],
    stdin_payload: Option<&str>,
    stopped: &Receiver<Infallible>,
) -> Result<String, String> {
    run_within(command, args, stdin_payload, stopped, REPLY_TIMEOUT)
}

fn run_within(
    command: &str,
    args: &[String],
    stdin_payload: Option<&str>,
    stopped: &Receiver<Infallible>,
    limit: Duration,
) -> Result<String, String> {
    let deadline = Instant::now() + limit;
    let stdin = match stdin_payload {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    let mut child = Command::new(command)
        .args(args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to spawn '{command}': {err}"))?;

    // Each pipe has a thread: a command that answers as it reads would
    // otherwise fill one and stop reading the other. A killed command's are
    // left to end by themselves, since a program it started may hold them.
    let stdin = child.stdin.take().zip(stdin_payload.map(str::to_owned));
    let written = thread::spawn(move || match stdin {
        Some((mut stdin, payload)) => stdin.write_all(payload.as_bytes()),
        None => Ok(()),
    });
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());
    let mut child = Running(child);

    let status = loop {
        let exited =
            (child.0.try_wait()).map_err(|err| format!("failed to wait for '{command}': {err}"))?;
        match exited {
            Some(status)
                if written.is_finished() && stdout.is_finished() && stderr.is_finished() =>
            {
                break status
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err(format!("{command} did not finish in {limit:?}"));
        }
        let waited = stopped.recv_timeout(Duration::from_millis(10));
        if waited == Err(RecvTimeoutError::Disconnected) {
            return Err(format!("{command} was stopped"));
        }
    };

    let failed = |err| format!("failed to read from '{command}': {err}");
    let stdout = joined(stdout).map_err(failed)?;
    let stderr = joined(stderr).map_err(failed)?;
    if !status.success() {
        let said = String::from_utf8_lossy(&stderr);
        return Err(format!("{command} failed: {}", said.trim()));
    }
    match joined(written) {
        // A command may answer without reading all it was sent.
        Err(err) if err.kind() != ErrorKind::BrokenPipe => {
            Err(format!("failed to write to '{command}': {err}"))
        }
        _ => Ok(String::from_utf8_lossy(&stdout).trim().to_string()),
    }
}

/// Reads `pipe` to its end on a thread, failing past
/// [`MAX_TEXT_BODY_BYTES`].
fn read_all(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            (&mut pipe)
                .take(MAX_TEXT_BODY_BYTES)
                .read_to_end(&mut bytes)?;
            // Read on without keeping it, so the command can still exit.
            if io::copy(&mut pipe, &mut io::sink())? > 0 {
                let reason = format!("it printed more than {MAX_TEXT_BODY_BYTES} bytes");
                return Err(io::Error::other(reason));
            }
        }
        Ok(bytes)
    })
}

fn joined<T>(thread: JoinHandle<io::Result<T>>) -> io::Result<T> {
    thread.join().expect("a pipe's thread does not panic")
}

/// Whether `command` runs, by asking its version.
pub(super) fn command_available(command: &str, stopped: &Receiver<Infallible>) -> bool {
    run_command(command, &["--version".to_string()], None, stopped).is_ok()
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn run(command: &str, args: &[&str], payload: &str, limit: Duration) -> Result<String, String> {
        let (_running, stopped) = mpsc::channel();
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        run_within(command, &args, Some(payload), &stopped, limit)
    }

    #[test]
    fn a_command_that_answers_while_it_reads_gets_the_whole_payload() {
        // Past what either pipe holds.
        let payload = "x".repeat(1 << 20);
        assert!(run("cat", &[], &payload, REPLY_TIMEOUT).unwrap() == payload);
    }

    #[test]
    fn a_command_need_not_read_its_payload() {
        let payload = "x".repeat(1 << 20);
        let answer = run("sh", &["-c", "echo done"], &payload, REPLY_TIMEOUT);
        assert_eq!(answer.as_deref(), Ok("done"));
    }

    #[test]
    fn a_failing_command_is_refused_with_what_it_said() {
        let script = "echo no model >&2; exit 3";
        let answer = run("sh", &["-c", script], "", REPLY_TIMEOUT);
        assert_eq!(answer.unwrap_err(), "sh failed: no model");
        let missing = run("fugue-no-such-command", &[], "", REPLY_TIMEOUT).unwrap_err();
        assert!(missing.contains("failed to spawn"), "{missing}");
    }

    #[test]
    fn a_command_that_prints_too_much_is_refused() {
        let bytes = (MAX_TEXT_BODY_BYTES + 1).to_string();
        let answer = run("head", &["-c", &bytes, "/dev/zero"], "", REPLY_TIMEOUT);
        let refusal = answer.unwrap_err();
        assert!(refusal.contains("printed more than"), "{refusal}");
    }

    #[test]
    fn a_command_that_never_exits_is_killed_at_its_limit_or_when_stopped() {
        let limit = Duration::from_millis(20);
        assert_eq!(
            run("sleep", &["600"], "", limit).unwrap_err(),
            "sleep did not finish in 20ms"
        );
        let (running, stopped) = mpsc::channel();
        drop(running);
        // `sh` leaves its `sleep` holding the pipes.
        let args = ["-c".to_string(), "sleep 5; echo done".to_string()];
        assert_eq!(
            run_command("sh", &args, None, &stopped).unwrap_err(),
            "sh was stopped"
        );
    }
}
