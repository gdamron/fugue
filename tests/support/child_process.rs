//! Runs a test in a process of its own, for a test that needs an environment
//! variable set: a process cannot safely change its own environment while
//! other tests run beside this one.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::Command;

/// Names the test a child process runs.
const CHILD: &str = "FUGUE_TEST_CHILD";

/// The folder `variable` names in a test that began with [`has_folder`].
pub fn folder(variable: &str) -> PathBuf {
    assert!(
        std::env::var_os(CHILD).is_some(),
        "begins with `has_folder`"
    );
    std::env::var_os(variable).expect("a child has it").into()
}

/// Whether this is the child process [`run`] started for the test at the
/// path `test` in this binary.
pub fn is_child(test: &str) -> bool {
    std::env::var(CHILD).as_deref() == Ok(test)
}

/// Runs `test`, the test that calls this, in a process of its own, its
/// environment set by `configure`. Panics unless it passes there.
pub fn run(test: &str, configure: impl FnOnce(&mut Command)) {
    // Another test's name would run that one, and this one would check
    // nothing. With one test thread, tests run on the main one.
    let caller = std::thread::current();
    let caller = caller.name().filter(|name| *name != "main");
    assert!(
        caller.is_none_or(|caller| caller == test),
        "{caller:?} names {test}"
    );
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([test, "--exact", "--include-ignored", "--nocapture"])
        .env(CHILD, test);
    configure(&mut child);
    let child = child
        .output()
        .expect("the test runs in a process of its own");
    let out = String::from_utf8_lossy(&child.stdout);
    let err = String::from_utf8_lossy(&child.stderr);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{test}:\n{out}\n{err}"
    );
    eprint!("{err}");
}

/// Whether `test` is already in a process of its own, where `variable` names
/// a new empty folder. If not, runs it in one, and returns once it has
/// passed.
pub fn has_folder(variable: &str, test: &str) -> bool {
    if is_child(test) {
        return true;
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("folder");
    std::fs::create_dir(&folder).unwrap();
    run(test, |child| {
        child.env(variable, &folder);
    });
    false
}
