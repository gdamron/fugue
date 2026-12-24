//! A local command that ends when fugue does.

use std::io;
#[cfg(unix)]
use std::io::Write;
use std::process::{Child, Command};

use crate::child_process::spawn;

/// A command and, on Unix, a process group that holds it and every program it
/// starts.
///
/// Out of fugue's group it gets no signal from the terminal fugue runs in, so
/// a watcher that leads its group kills them all once fugue has ended, however
/// it ended. Dropping this ends only the watcher.
///
/// The command does not lead its group, so a script reaches what it started
/// with `kill 0`, not with `kill -- -$$`.
pub(super) struct Watched {
    pub(super) child: Child,
    #[cfg(unix)]
    watcher: Watcher,
}

impl Watched {
    /// The watcher is started first and `command` joins its group before it
    /// runs, so no command that stays in it is ever unwatched. One that moves
    /// to another group is missed if fugue ends before the watcher has its id.
    ///
    /// A `pre_exec` hook would make std start it by `fork`, and the audio
    /// thread would then fault on each page it writes.
    #[cfg(unix)]
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;

        let watcher = Watcher::start()
            .map_err(|err| io::Error::other(format!("cannot start its watcher: {err}")))?;
        let child = spawn(command.process_group(watcher.0.id() as libc::pid_t))?;
        let mut watched = Self { child, watcher };
        if let Err(err) = watched.watcher.follow(watched.child.id()) {
            // Unwatched, it could go on spending tokens after fugue.
            watched.kill();
            return Err(io::Error::other(format!("cannot watch it: {err}")));
        }
        Ok(watched)
    }

    #[cfg(not(unix))]
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        spawn(command).map(|child| Self { child })
    }

    /// Kills the command and, on Unix, every program in its group. To be
    /// called before the command is waited for, while its id is still its own.
    pub(super) fn kill(&mut self) {
        // First, so that it can move to no other group.
        let _ = self.child.kill();
        // One it may have made since it joined the watcher's.
        #[cfg(unix)]
        kill_group(self.child.id());
        let _ = self.child.wait();
        // Once it is gone: macOS passes over a program whose fork is under way.
        #[cfg(unix)]
        kill_group(self.watcher.0.id());
    }
}

#[cfg(unix)]
fn kill_group(id: u32) {
    // SAFETY: `killpg` only sends a signal.
    unsafe { libc::killpg(id as libc::pid_t, libc::SIGKILL) };
}

/// A shell that leads a process group, and kills it once its input closes,
/// which only fugue holds open. It kills the command it is told to follow and
/// that command's group too: some, such as `timeout`, move to one of their own.
///
/// It cannot tell whether the id is still the command's. Fugue ends it once
/// the command has been waited for, so only a fugue that dies between the two,
/// or whose end of the input another program holds, leaves it with a stale one.
#[cfg(unix)]
struct Watcher(Child);

#[cfg(unix)]
impl Watcher {
    /// Ignores what a terminal can send the group: a command that reads the
    /// terminal has the whole group stopped. The command is killed before the
    /// groups, so that it cannot move from one to the other between them. The
    /// pause lets a fork it had under way finish, which macOS passes over.
    const SCRIPT: &str = "trap '' HUP INT QUIT TERM TSTP TTIN TTOU
        read command; read _
        [ \"$command\" ] && kill -9 \"$command\" \"-$command\"
        sleep 0.1; kill -9 0";

    fn start() -> io::Result<Self> {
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
            .process_group(0);
        spawn(&mut shell).map(Self)
    }

    fn follow(&mut self, command: u32) -> io::Result<()> {
        let input = self.0.stdin.as_mut().expect("its input is piped");
        // In one write, so no id is read cut short.
        input.write_all(format!("{command}\n").as_bytes())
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
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::test_support::program::{Program, START_SLEEP};
    use crate::test_support::{wait_until, WAIT_TIMEOUT};

    /// A command killed when this is dropped, as a failing test drops it, unless
    /// it has ended: its id may then be another program's.
    struct Killed(Watched);

    impl Killed {
        /// Closes the watcher's input, as fugue's end does.
        fn close_input(&mut self) {
            drop(self.0.watcher.0.stdin.take());
        }
    }

    impl Drop for Killed {
        fn drop(&mut self) {
            if let Ok(None) = self.0.child.try_wait() {
                self.0.kill();
            }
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
    fn a_command_that_moves_to_a_group_of_its_own_is_killed_with_what_it_started() {
        let kills: [fn(&mut Killed); 2] = [Killed::close_input, |command| command.0.kill()];
        for kill in kills {
            let files = tempfile::tempdir().unwrap();
            let ready = files.path().join("ready");
            let moved = "setpgrp(0, 0); exec @ARGV";
            let command = &mut Command::new("perl");
            command.args(["-e", moved, "sh", "-c", &format!("{START_SLEEP} wait")]);
            let mut command = Killed(Watched::start(command.arg(&ready)).unwrap());
            let program = Program::written_to(&ready);
            kill(&mut command);
            assert!(program.ends());
        }
    }

    /// Set for a host that the test below runs.
    const HOST: &str = "FUGUE_HOST_KILLED_AS_IT_STARTS_A_COMMAND";

    #[test]
    fn a_command_whose_host_is_killed_as_it_starts_dies_too() {
        let mut host = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "agents::native::backends::watched::tests::host"])
            .arg("--ignored")
            .env(HOST, "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // The command holds the host's output open for as long as it runs, and
        // runs until the host's input, held here, closes.
        let mut output = host.stdout.take().unwrap();
        let (ending, ended) = mpsc::channel();
        thread::spawn(move || ending.send(output.read_to_end(&mut Vec::new()).is_ok()));
        let ended = ended.recv_timeout(WAIT_TIMEOUT);
        drop(host.stdin.take());
        assert!(!host.wait().unwrap().success(), "the host was not killed");
        assert_eq!(ended, Ok(true), "the command outlived its host");
    }

    /// A host killed once its command has joined the watcher's group and is
    /// about to run, before the watcher can be told its id. The hook that does
    /// it makes this command start by `fork`, unlike those of an agent.
    #[test]
    #[ignore = "run by the test above, which it is killed for"]
    fn host() {
        if std::env::var_os(HOST).is_none() {
            return;
        }
        let host = std::process::id() as libc::pid_t;
        let mut command = Command::new("cat");
        // SAFETY: `kill` may be called between a fork and an exec.
        unsafe {
            command.pre_exec(move || {
                libc::kill(host, libc::SIGKILL);
                Ok(())
            });
        }
        // Kept: dropping it would end the watcher.
        let _watched = Watched::start(&mut command);
        loop {
            thread::park();
        }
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
