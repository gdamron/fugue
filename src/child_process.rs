//! Starting the programs fugue runs.

use std::io;
use std::process::{Child, Command};

use crate::audio_thread::ControlLock;

/// Starts `command`, one at a time across the process.
///
/// Where a pipe cannot be made close-on-exec in one step (macOS), a program
/// started meanwhile would inherit it, and hold it open after fugue has closed
/// it or ended. A program the host starts by itself is not covered.
pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    static STARTING: ControlLock<()> = ControlLock::new(());
    let _starting = STARTING.lock().unwrap_or_else(|held| held.into_inner());
    command.spawn()
}
