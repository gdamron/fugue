//! An agent's worker, served by backends that need no program or service.

use std::path::Path;

use serde_json::{json, Value};

#[cfg(unix)]
use crate::test_support::program::{Program, START_SLEEP};
use crate::test_support::wait_until;
use crate::{
    AgentControls, ControlSurface, ControlValue, Invention, InventionBuilder, NullBackend,
    RunningInvention,
};

/// A running piece of one `agent` with `config`, and that agent's controls.
fn piece(config: Value) -> (RunningInvention, AgentControls) {
    let document = json!({
        "version": "1.0.0",
        "modules": [{ "id": "agent", "type": "agent", "config": config }, { "id": "dac", "type": "dac" }],
        "connections": []
    });
    let piece = Invention::from_json(&document.to_string()).unwrap();
    let (runtime, handles) = InventionBuilder::new(48_000).build(piece).unwrap();
    let running = (runtime.start_with_backend(NullBackend::new(48_000))).unwrap();
    (running, handles.get("agent.controls").unwrap())
}

/// The config of an agent whose command creates `asked`, then answers once
/// `answer` exists.
#[cfg(unix)]
fn waiting_command(asked: &Path, answer: &Path) -> Value {
    let script = r#": > "$0"; until [ -e "$1" ]; do sleep 0.01; done; echo done"#;
    json!({ "backend": "local_command", "command": "sh", "args": ["-c", script, asked, answer] })
}

fn answered(controls: &AgentControls) -> bool {
    controls.get_control("request_count") == Ok(ControlValue::Number(1.0))
        && controls.get_control("status") == Ok("idle".to_string().into())
}

#[cfg(unix)]
#[test]
fn a_request_answered_after_its_module_is_replaced_is_the_old_modules() {
    let files = tempfile::tempdir().unwrap();
    let (asked, answer) = (files.path().join("asked"), files.path().join("answer"));
    let (running, old) = piece(waiting_command(&asked, &answer));
    old.increment_trigger();
    assert!(wait_until(|| asked.exists()), "no request was made");

    // Replaced with the old module's worker left running, as it is until a
    // swap has landed.
    let controller = running.controller();
    controller.remove_module("agent").unwrap();
    controller
        .add_module("agent", "agent", &json!({ "backend": "test:echo" }))
        .unwrap();
    std::fs::write(&answer, "").unwrap();
    assert!(wait_until(|| answered(&old)), "the request never ended");

    assert_eq!(
        old.get_control("last_response"),
        Ok("done".to_string().into())
    );
    for (key, untouched) in [
        ("history", "[]".to_string().into()),
        ("last_response", String::new().into()),
        ("request_count", ControlValue::Number(0.0)),
    ] {
        assert_eq!(
            running.get_control("agent", key).unwrap(),
            untouched,
            "{key}"
        );
    }
    running.stop();
}

#[test]
fn triggers_while_disabled_make_one_request_once_enabled() {
    let (running, agent) = piece(json!({ "backend": "test:echo", "enabled": false }));
    for _ in 0..2 {
        agent.increment_trigger();
    }
    // A reset is served while disabled: once it is, the worker has passed the
    // triggers by.
    agent
        .set_telemetry("last_error", "earlier".to_string().into())
        .unwrap();
    agent.increment_reset();
    let cleared = || agent.get_control("last_error") == Ok(String::new().into());
    assert!(wait_until(cleared), "the reset was never served");
    assert_eq!(
        agent.get_control("request_count"),
        Ok(ControlValue::Number(0.0))
    );

    (running.set_control("agent", "enabled", ControlValue::Bool(true))).unwrap();
    assert!(wait_until(|| answered(&agent)), "the trigger was lost");
    running.stop();
    assert_eq!(
        agent.get_control("request_count"),
        Ok(ControlValue::Number(1.0))
    );
}

/// A piece whose agent has been asked, and runs a command that never ends:
/// the program the command starts writes its id to `ready`.
#[cfg(unix)]
fn piece_running_a_command(ready: &Path) -> RunningInvention {
    let script = format!("{START_SLEEP} wait");
    let (running, agent) = piece(json!({
        "backend": "local_command", "command": "sh", "args": ["-c", script, ready]
    }));
    agent.increment_trigger();
    running
}

#[cfg(unix)]
#[test]
fn dropping_a_piece_kills_what_its_agents_command_started() {
    let files = tempfile::tempdir().unwrap();
    let ready = files.path().join("ready");
    let running = piece_running_a_command(&ready);
    let program = Program::written_to(&ready);
    drop(running);
    assert!(program.ends(), "the command outlived its piece");
}

/// Set to the file that a host run by the test below says its command in.
#[cfg(unix)]
const HOST: &str = "FUGUE_AGENT_HOST_READY";

#[cfg(unix)]
#[test]
fn killing_the_host_kills_what_its_agents_command_started() {
    let files = tempfile::tempdir().unwrap();
    let ready = files.path().join("ready");
    let mut host = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agents::native::tests::host", "--ignored"])
        .env(HOST, &ready)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // A failure to start is told once the host is gone.
    let program = std::panic::catch_unwind(|| Program::written_to(&ready));
    host.kill().unwrap();
    host.wait().unwrap();
    assert!(program.unwrap().ends(), "the command outlived its host");
}

/// A host for the test above to kill.
#[cfg(unix)]
#[test]
#[ignore = "run by the test above, which kills it"]
fn host() {
    let Ok(ready) = std::env::var(HOST) else {
        return;
    };
    let _running = piece_running_a_command(Path::new(&ready));
    loop {
        std::thread::park();
    }
}
