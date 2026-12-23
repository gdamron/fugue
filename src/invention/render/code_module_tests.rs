//! `code` modules in an offline render: their hooks run, and a host can
//! read and report their state.

use serde_json::json;

use super::test_support::loaded;
use super::RenderEngine;
use crate::invention::runtime::GraphCommandError;
use crate::test_support::wait_until;
use crate::ControlValue;

/// A render of module `code1`, a `code` module of `config`, and a dac.
fn with_code(config: serde_json::Value) -> RenderEngine {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "code1", "type": "code", "config": config },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    loaded(&document.to_string())
}

/// Boot hooks run on the code module's script thread, which a loaded
/// machine can leave waiting, so each is waited for.
#[test]
fn a_boot_hook_runs_however_the_script_names_it() {
    let add = "graph.addModule('made', 'oscillator', { frequency: 330.0 })";
    for config in [
        json!({ "script": format!("function init() {{ {add} }}") }),
        json!({ "script": format!("(() => ({{ init() {{ {add} }} }}))()") }),
        json!({ "script": format!("function boot() {{ {add} }}"), "entrypoint": "boot" }),
        json!({ "script": format!("globalThis.init = function () {{ {add} }}") }),
    ] {
        let engine = with_code(config.clone());
        let made = || engine.list_modules().iter().any(|m| m.id == "made");
        assert!(wait_until(made), "{config}");
    }
}

#[test]
fn a_code_module_reads_as_configured_or_as_the_defaults() {
    let script = "function boot() {}";
    let config = json!({ "script": script, "entrypoint": "boot", "tick_rate": 8.0 });
    let engine = with_code(config);
    let module = engine.get_code_module("code1").unwrap();
    assert_eq!((&*module.id, &*module.script), ("code1", script));
    assert_eq!((&*module.entrypoint, module.enabled), ("boot", true));
    assert_eq!(module.tick_rate, 8.0);
    let listed = engine.list_code_modules().unwrap();
    let ids: Vec<_> = listed.iter().map(|module| &*module.id).collect();
    assert_eq!(ids, ["code1"], "the dac is no code module");

    let plain = with_code(json!({ "script": "" }));
    let module = plain.get_code_module("code1").unwrap();
    assert_eq!((&*module.entrypoint, module.tick_rate), ("init", 0.0));
}

#[test]
fn a_module_that_runs_no_code_is_refused_by_id() {
    let engine = with_code(json!({ "script": "" }));
    for id in ["dac", "nope"] {
        let error = engine.get_code_module(id).unwrap_err();
        assert!(matches!(error, GraphCommandError::UnknownModule(unknown) if unknown == id));
    }
}

#[test]
fn a_host_reports_a_code_modules_status_and_error() {
    let engine = with_code(json!({ "script": "function init() {}" }));
    let read = |key| engine.get_control("code1", key).unwrap();
    // The script's own thread reports until it has started.
    assert!(wait_until(|| read("status") == "running".into()));
    engine.set_code_module_status("code1", "waiting").unwrap();
    engine.set_code_module_error("code1", "no input").unwrap();
    assert_eq!(read("status"), ControlValue::from("waiting"));
    assert_eq!(read("last_error"), ControlValue::from("no input"));
}
