//! A program that a test's command starts, by its process id.

use std::path::Path;

use super::wait_until;

/// Shell script that starts a `sleep` in the background and writes its id to
/// `$0` in one step, so none is read cut short.
pub(crate) const START_SLEEP: &str = r#"sleep 600 & echo $! > "$0.part"; mv "$0.part" "$0"; "#;

/// A running program, killed when this is dropped.
pub(crate) struct Program(libc::pid_t);

impl Program {
    /// The program whose id a script writes to `path`, once it has.
    pub(crate) fn written_to(path: &Path) -> Self {
        assert!(wait_until(|| path.exists()), "no program was started");
        let id = std::fs::read_to_string(path).unwrap();
        Self(id.trim().parse().unwrap())
    }

    pub(crate) fn is_running(&self) -> bool {
        // SAFETY: signal 0 only asks whether the program is there.
        unsafe { libc::kill(self.0, 0) == 0 }
    }

    /// Whether it ends within a test's wait.
    pub(crate) fn ends(&self) -> bool {
        wait_until(|| !self.is_running())
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if self.is_running() {
            // SAFETY: `kill` only sends a signal.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}
