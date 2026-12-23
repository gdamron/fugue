//! A local command that ends when fugue does.

use std::io;
use std::process::{Child, Command};

use crate::child_process::spawn;

/// A command and, on Unix, a process group of its own that holds every
/// program it starts.
///
/// Out of fugue's group it gets no signal from the terminal fugue runs in, so
/// a watcher in its group kills them all once fugue has ended, however it
/// ended. Dropping this ends only the watcher.
pub(super) struct Watched {
    pub(super) child: Child,
    /// Held to be ended with it.
    #[cfg(unix)]
    watcher: Option<Watcher>,
}

impl Watched {
    #[cfg(unix)]
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;

        let child = spawn(command.process_group(0))?;
        let watcher = Watcher::start(child.id());
        let mut watched = Self {
            child,
            watcher: None,
        };
        match watcher {
            Ok(watcher) => watched.watcher = Some(watcher),
            // Its group is gone: the command has moved to one of its own.
            Err(err) if err.raw_os_error() == Some(libc::EPERM) => {}
            // Unwatched, it could go on spending tokens after fugue.
            Err(err) => {
                watched.kill();
                return Err(io::Error::other(format!("cannot watch it: {err}")));
            }
        }
        Ok(watched)
    }

    #[cfg(not(unix))]
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        spawn(command).map(|child| Self { child })
    }

    /// Kills the command and, on Unix, every program in its group.
    pub(super) fn kill(&mut self) {
        // A group keeps its id while any program is in it, so this reaches
        // what the command started even once the command has exited.
        // SAFETY: `killpg` only sends a signal.
        #[cfg(unix)]
        unsafe {
            libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A shell that kills its process group once its input closes, which only
/// fugue holds open.
#[cfg(unix)]
struct Watcher(Child);

#[cfg(unix)]
impl Watcher {
    /// Ignores what a terminal can send the group: a command that reads the
    /// terminal has the whole group stopped.
    const SCRIPT: &str = "trap '' HUP INT QUIT TERM TSTP TTIN TTOU; read _; kill -9 0";

    fn start(group: u32) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;

        let mut shell = Command::new("/bin/sh");
        shell
            .args(["-c", Self::SCRIPT])
            // An exported shell function could stand in for `read` or `kill`.
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(group as i32);
        spawn(&mut shell).map(Self)
    }
}

#[cfg(unix)]
impl Drop for Watcher {
    fn drop(&mut self) {
        // Held until the shell is gone, or it would kill the programs the
        // command leaves running. `wait` alone would close it first.
        let _input = self.0.stdin.take();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::thread;

    use super::*;
    use crate::test_support::program::{Program, START_SLEEP};
    use crate::test_support::wait_until;

    /// A command killed when this is dropped, as a failing test drops it.
    struct Killed(Watched);

    impl Killed {
        /// Closes the watcher's input, as fugue's end does.
        fn close_input(&mut self) {
            drop(self.0.watcher.as_mut().unwrap().0.stdin.take());
        }
    }

    impl Drop for Killed {
        fn drop(&mut self) {
            self.0.kill();
        }
    }

    /// A command that has started a `sleep` and, if it `waits`, goes on.
    fn started(waits: bool) -> (Watched, Program) {
        let files = tempfile::tempdir().unwrap();
        let ready = files.path().join("ready");
        let script = format!("{START_SLEEP} {}", if waits { "wait" } else { "" });
        let command = &mut Command::new("sh");
        let watched = Watched::start(command.args(["-c", &script]).arg(&ready)).unwrap();
        (watched, Program::written_to(&ready))
    }

    #[test]
    fn a_command_and_what_it_started_die_once_fugue_closes_the_watchers_input() {
        let (command, program) = started(true);
        let mut command = Killed(command);
        command.close_input();
        assert!(wait_until(|| command.0.child.try_wait().unwrap().is_some()));
        assert!(program.ends());
    }

    #[test]
    fn what_a_command_leaves_running_is_left_alone() {
        let (mut command, program) = started(false);
        assert!(command.child.wait().unwrap().success());
        drop(command);
        // The watcher has been waited for, so it kills nothing now.
        assert!(program.is_running());
    }

    #[test]
    fn commands_started_together_do_not_hold_each_others_watchers() {
        let start = || Killed(Watched::start(Command::new("sleep").arg("600")).unwrap());
        let mut commands: Vec<Killed> = thread::scope(|scope| {
            let some = || (0..20).map(|_| start()).collect::<Vec<_>>();
            let starting: Vec<_> = (0..5).map(|_| scope.spawn(some)).collect();
            (starting.into_iter())
                .flat_map(|started| started.join().unwrap())
                .collect()
        });
        // One at a time, so that one held open by the rest shows.
        let held = commands.iter_mut().position(|command| {
            command.close_input();
            !wait_until(|| command.0.child.try_wait().unwrap().is_some())
        });
        assert_eq!(held, None, "a watcher never saw its input close");
    }
}
