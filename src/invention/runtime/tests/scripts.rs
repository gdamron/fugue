//! What a code module's script does to the invention running it. Its hooks
//! run on a thread of their own, so each test waits for what they do.

use super::*;
use serde_json::{json, Value};

/// A running invention whose code module `code1` has `config`.
fn running_script(config: Value) -> RunningInvention {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "code1", "type": "code", "config": config },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    build(&document.to_string())
        .start_with_backend(TickBackend::new(48_000))
        .unwrap()
}

#[test]
fn a_scripts_init_runs_however_the_script_gives_it() {
    for script in [
        "function init() { graph.addModule('live', 'oscillator', {}) }",
        "(() => ({ init() { graph.addModule('live', 'oscillator', {}) } }))()",
        "globalThis.init = function () { graph.addModule('live', 'oscillator', {}) }",
    ] {
        let running = running_script(json!({ "script": script }));
        assert!(wait_for_module(&running, "live"), "{script}");
        running.stop();
    }
}

#[test]
fn a_scripts_tick_writes_controls() {
    let script = "function tick() { graph.setControl('code1', 'last_error', 'tick-ran') }";
    let running = running_script(json!({ "tick_rate": 20.0, "script": script }));
    let ticked = ControlValue::String("tick-ran".to_string());
    assert!(wait_until(|| {
        running.get_control("code1", "last_error").unwrap() == ticked
    }));
    running.stop();
}

#[test]
fn a_scripts_console_output_is_announced_as_its_modules_activity() {
    let script = "function tick() { console.log('conducting', 'section B') }";
    let running = running_script(json!({ "tick_rate": 20.0, "script": script }));
    let sink = Arc::new(RecordingSink::default());
    running.set_event_sink(sink.clone());
    let logged = (
        "code1".to_string(),
        "[log] conducting section B".to_string(),
    );
    assert!(
        wait_until(|| sink.agent_activities().contains(&logged)),
        "{:?}",
        sink.agent_activities()
    );
    running.stop();
}

#[test]
fn a_module_a_script_added_can_be_removed_with_no_rebuild_on_the_audio_thread() {
    let running = build(
        r#"{ "version": "1.0.0", "modules": [{ "id": "dac", "type": "dac" }], "connections": [] }"#,
    )
    .start_with_backend(TickBackend::new(48_000))
    .unwrap();
    assert_eq!(running.list_modules().len(), 1);
    let script = "function init() { graph.addModule('live', 'oscillator', {}) }";
    (running.add_module("code1", "code", &json!({ "script": script }))).unwrap();
    assert!(wait_for_module(&running, "live"));

    let before = running.live.generation();
    running.remove_module("live").unwrap();
    assert!(!(running.list_modules().iter()).any(|module| module.id == "live"));
    let removed = running.live.generation();
    assert!(removed > before, "the removal publishes");
    assert!(wait_until(|| running.live.installed(removed)));

    // The device has played, and installed each edit as compiled.
    let played = |status: crate::RuntimeStatus| {
        (status.diagnostics).is_some_and(|diagnostics| diagnostics.callback_count > 0)
    };
    assert!(wait_until(|| played(running.status())));
    assert!(played(running.full_snapshot().status));
    let diagnostics = running.status().diagnostics.unwrap();
    assert_eq!(diagnostics.graph_rebuild_count, 0);
    running.stop();
}
