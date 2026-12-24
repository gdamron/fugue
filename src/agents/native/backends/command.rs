//! Local commands run to their end, or killed.

use std::io::{self, ErrorKind, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::watched::Watched;
use crate::http::{MAX_TEXT_BODY_BYTES, REPLY_TIMEOUT};
use crate::module_workers::Stopped;

/// Longest a command may take to say its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// What `command` prints, trimmed, once it has read `stdin_payload` and
/// exited. It is killed when `stopped` is set, and is held to the limits of a
/// provider's reply.
pub(super) fn run_command(
    command: &str,
    args: &[String],
    stdin_payload: Option<&str>,
    stopped: &Stopped,
) -> Result<String, String> {
    run_within(command, args, stdin_payload, stopped, REPLY_TIMEOUT)
}

/// Refuses a `command` that does not run, saying why, by asking its version.
pub(super) fn check_available(command: &str, stopped: &Stopped) -> Result<(), String> {
    check_runs(command, &["--version"], VERSION_TIMEOUT, stopped)?;
    match stopped.is_set() {
        true => Err(format!("{command} was stopped")),
        false => Ok(()),
    }
}

/// Refuses a `command` that does not exit with success within `limit`.
/// Nothing reads what it prints, so nothing waits for what it leaves running.
fn check_runs(
    command: &str,
    args: &[&str],
    limit: Duration,
    stopped: &Stopped,
) -> Result<(), String> {
    let mut probe = Command::new(command);
    (probe.args(args))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let missing = || format!("missing command '{command}'");
    let mut probe = Watched::start(&mut probe).map_err(|err| match err.kind() {
        ErrorKind::NotFound => missing(),
        _ => format!("'{command}' did not start: {err}"),
    })?;
    let shown = format!("'{command} {}'", args.join(" "));
    let status = wait(&shown, &mut probe, limit, stopped, || true)?;
    status.success().then_some(()).ok_or_else(missing)
}

fn run_within(
    command: &str,
    args: &[String],
    stdin_payload: Option<&str>,
    stopped: &Stopped,
    limit: Duration,
) -> Result<String, String> {
    let stdin = match stdin_payload {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    let mut program = Command::new(command);
    (program.args(args))
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut watched = Watched::start(&mut program)
        .map_err(|err| format!("failed to spawn '{command}': {err}"))?;
    let child = &mut watched.child;

    // Each pipe has a thread: a command that answers as it reads would
    // otherwise fill one and stop reading the other. A killed command's are
    // left to end by themselves, since a program outside its group may hold
    // them.
    let stdin = child.stdin.take().zip(stdin_payload.map(str::to_owned));
    let written = thread::spawn(move || match stdin {
        Some((mut stdin, payload)) => stdin.write_all(payload.as_bytes()),
        None => Ok(()),
    });
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());

    let piped = || written.is_finished() && stdout.is_finished() && stderr.is_finished();
    let status = wait(command, &mut watched, limit, stopped, piped)?;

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

/// Waits for `watched` to exit and `piped` to hold, or kills it at `limit` or
/// once `stopped` is set.
fn wait(
    command: &str,
    watched: &mut Watched,
    limit: Duration,
    stopped: &Stopped,
    piped: impl Fn() -> bool,
) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + limit;
    let refusal = loop {
        // Waited for last: until then its id, which `kill` uses, stays its own.
        let exited = if piped() {
            watched.child.try_wait()
        } else {
            Ok(None)
        };
        match exited {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(err) => break format!("failed to wait for '{command}': {err}"),
        }
        if stopped.is_set() {
            break format!("{command} was stopped");
        }
        if Instant::now() >= deadline {
            break format!("{command} did not finish in {limit:?}");
        }
        thread::sleep(Duration::from_millis(10));
    };
    watched.kill();
    Err(refusal)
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

#[cfg(all(test, unix))]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::test_support::program::{Program, START_SLEEP};
    use crate::test_support::WAIT_TIMEOUT;

    fn run(command: &str, args: &[&str], payload: &str, limit: Duration) -> Result<String, String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        run_within(command, &args, Some(payload), &Stopped::default(), limit)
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
    fn a_command_that_never_exits_is_killed_at_its_limit() {
        let limit = Duration::from_millis(20);
        assert_eq!(
            run("sleep", &["600"], "", limit).unwrap_err(),
            "sleep did not finish in 20ms"
        );
    }

    #[test]
    fn stopping_a_command_kills_what_it_started() {
        let files = tempfile::tempdir().unwrap();
        let ready = files.path().join("ready");
        let script = format!("{START_SLEEP} wait");
        let args = ["-c", &script, ready.to_str().unwrap()].map(str::to_string);
        let stopped = Stopped::default();
        let stop = stopped.clone();
        let (answering, answer) = mpsc::channel();
        thread::spawn(move || answering.send(run_command("sh", &args, None, &stopped)));
        let started = Program::written_to(&ready);
        stop.set();
        assert_eq!(
            answer.recv_timeout(WAIT_TIMEOUT),
            Ok(Err("sh was stopped".to_string()))
        );
        assert!(started.ends(), "the program under `sh` still runs");
    }

    #[test]
    fn a_version_probe_does_not_wait_for_what_it_leaves_running() {
        let files = tempfile::tempdir().unwrap();
        let ready = files.path().join("ready");
        let running = Stopped::default();
        let runs = |args: &[&str]| check_runs("sh", args, VERSION_TIMEOUT, &running);
        assert_eq!(runs(&["-c", START_SLEEP, ready.to_str().unwrap()]), Ok(()));
        assert!(Program::written_to(&ready).is_running());
        assert!(runs(&["-c", "exit 1"]).is_err());
    }

    #[test]
    fn a_command_that_is_missing_and_one_that_is_slow_are_told_apart() {
        let running = Stopped::default();
        assert_eq!(
            check_available("fugue-no-such-command", &running).unwrap_err(),
            "missing command 'fugue-no-such-command'"
        );
        let limit = Duration::from_millis(20);
        assert_eq!(
            check_runs("sleep", &["600"], limit, &running).unwrap_err(),
            "'sleep 600' did not finish in 20ms"
        );
    }
}
