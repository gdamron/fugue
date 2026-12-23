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

/// Whether the test at the path `test` in this binary is already in a
/// process of its own, where `variable` names a new empty folder. If not,
/// runs it in one, and returns once it has passed.
pub fn has_folder(variable: &str, test: &str) -> bool {
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return true;
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("folder");
    std::fs::create_dir(&folder).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--include-ignored", "--nocapture"])
        .env(CHILD, test)
        .env(variable, &folder)
        .output()
        .expect("the test runs in a process of its own");
    let out = String::from_utf8_lossy(&child.stdout);
    let err = String::from_utf8_lossy(&child.stderr);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{test}:\n{out}\n{err}"
    );
    eprint!("{err}");
    false
}
