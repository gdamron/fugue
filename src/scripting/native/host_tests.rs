//! A script's host: what it shows of its script, and on which module.

use std::net::TcpListener;

use serde_json::json;

use super::ScriptManager;
use crate::module_workers::module_controls;
use crate::modules::CodeControls;
use crate::test_support::wait_until;
use crate::{Invention, InventionBuilder, NullBackend, RunningInvention};

/// A running piece of one `code` module with `script`, its host started by
/// the manager alone, and the module's controls.
fn hosted(script: &str) -> (RunningInvention, ScriptManager, CodeControls) {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "code", "type": "code", "config": { "script": script } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    let piece = Invention::from_json(&document.to_string()).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(piece).unwrap();
    let running = (runtime.start_without_hosts(NullBackend::new(48_000))).unwrap();
    let scripts = ScriptManager::default();
    scripts.start_all(running.controller());
    let controls = module_controls(&running.controller(), "code").unwrap();
    (running, scripts, controls)
}

#[test]
fn a_host_shows_whether_its_script_runs_failed_or_was_stopped() {
    let (_running, scripts, code) = hosted("function reset() { throw 'no' }");
    assert!(wait_until(|| code.status() == "running"));
    scripts.reset_module("code");
    assert!(wait_until(|| code.last_error().contains("no")));
    assert_eq!(code.status(), "error");
    scripts.stop_module("code");
    assert_eq!(code.status(), "stopped");
    assert_eq!(scripts.running(), 0);
}

/// It ticks on by the wall clock, so it presses keys of a paused piece.
#[test]
fn a_script_pressing_keys_during_a_pause_runs_on_with_them_dropped() {
    let (running, scripts, code) = hosted(
        "graph.addModule('keys', 'note_player', {});
         function reset() {
             var last = graph.setControl('keys', 'note_on', 60);
             const after = () => ({ when: { kind: 'after_request', request: last } });
             last = graph.setControl('keys', 'note_off', 60, after());
             last = graph.setControl('keys', 'note_on', 64, after());
             graph.setControl('keys', 'velocity', 0.25)
         }",
    );
    assert!(wait_until(|| code.status() == "running"));
    running.pause();
    scripts.reset_module("code");
    let velocity = || running.get_control("keys", "velocity").unwrap();
    assert!(wait_until(|| velocity() == 0.25.into()));
    assert_eq!(
        (code.status(), code.last_error()),
        ("running".into(), "".into())
    );
}

#[test]
fn a_script_started_again_over_the_cable_it_made_runs_and_adds_none() {
    let (running, scripts, code) = hosted(
        "graph.addModule('osc', 'oscillator', {});
         graph.connect('osc', 'audio', 'dac', 'audio')",
    );
    let started = || wait_until(|| ["running", "error"].contains(&code.status().as_str()));
    for start in 1..=2 {
        assert!(started());
        assert_eq!(
            (code.status(), code.last_error()),
            ("running".into(), "".into())
        );
        let piece = running.document().unwrap();
        assert_eq!(piece.connections.len(), 1, "start {start}");
        scripts.stop_module("code");
        scripts.start_all(running.controller());
    }
}

#[test]
fn a_script_that_fails_after_its_module_is_replaced_shows_it_on_the_old_one() {
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", service.local_addr().unwrap());
    let (running, _scripts, old) = hosted(&format!("graph.fetch('{url}')"));
    let asked = service.accept().unwrap();

    // Replaced with the old module's host left running, as it is until a
    // swap has landed.
    let controller = running.controller();
    controller.remove_module("code").unwrap();
    controller.add_module("code", "code", &json!({})).unwrap();
    let new: CodeControls = module_controls(&controller, "code").unwrap();
    // Hangs up, and answers no second try.
    drop((service, asked));

    assert!(
        wait_until(|| !old.last_error().is_empty()),
        "it never failed"
    );
    assert_eq!(old.status(), "error");
    assert_eq!((new.status(), new.last_error()), ("idle".into(), "".into()));
}
