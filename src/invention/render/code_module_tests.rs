//! `code` modules in an offline render: their hooks run, and a host can
//! read their state.

use super::{CodeModuleRuntimeInfo, RenderEngine};
use crate::test_support::wait_until;

/// Waits for the graph to list `module_id`. Boot hooks run on the code
/// module's script thread, which a loaded machine can leave waiting well past
/// any fixed sleep.
fn wait_for_module(engine: &RenderEngine, module_id: &str) -> bool {
    wait_until(|| {
        engine
            .list_modules()
            .into_iter()
            .any(|module| module.id == module_id)
    })
}

#[test]
fn render_engine_runs_code_module_init_hook() {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "version": "1.0.0",
            "modules": [
                {
                    "id": "code1",
                    "type": "code",
                    "config": {
                        "script": "function init() { graph.addModule('osc_from_code', 'oscillator', { waveform: 'sine', frequency: 330.0 }) }"
                    }
                },
                { "id": "dac", "type": "dac" }
            ],
            "connections": []
        }"#,
        )
        .unwrap();

    assert!(wait_for_module(&engine, "osc_from_code"));
}

#[test]
fn render_engine_lists_code_module_runtime_info() {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "version": "1.0.0",
            "modules": [
                {
                    "id": "code1",
                    "type": "code",
                    "config": {
                        "script": "function init() {}",
                        "entrypoint": "init",
                        "enabled": true,
                        "tick_rate": 8.0
                    }
                },
                { "id": "dac", "type": "dac" }
            ],
            "connections": []
        }"#,
        )
        .unwrap();

    let modules = engine.list_code_modules().unwrap();
    assert_eq!(modules.len(), 1);
    assert!(matches!(
        &modules[0],
        CodeModuleRuntimeInfo {
            id,
            entrypoint,
            enabled,
            tick_rate,
            ..
        } if id == "code1" && entrypoint == "init" && *enabled && (*tick_rate - 8.0).abs() < f32::EPSILON
    ));
}

#[test]
fn render_engine_supports_returned_lifecycle_object() {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "version": "1.0.0",
            "modules": [
                {
                    "id": "code1",
                    "type": "code",
                    "config": {
                        "script": "(() => ({ init() { graph.addModule('osc_from_object', 'oscillator', { waveform: 'sine', frequency: 440.0 }) } }))()"
                    }
                },
                { "id": "dac", "type": "dac" }
            ],
            "connections": []
        }"#,
        )
        .unwrap();

    assert!(wait_for_module(&engine, "osc_from_object"));
}

#[test]
fn render_engine_supports_custom_entrypoint_function() {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "version": "1.0.0",
            "modules": [
                {
                    "id": "code1",
                    "type": "code",
                    "config": {
                        "entrypoint": "boot",
                        "script": "function boot() { graph.addModule('osc_from_boot', 'oscillator', { waveform: 'sine', frequency: 660.0 }) }"
                    }
                },
                { "id": "dac", "type": "dac" }
            ],
            "connections": []
        }"#,
        )
        .unwrap();

    assert!(wait_for_module(&engine, "osc_from_boot"));
}

#[test]
fn render_engine_keeps_legacy_globalthis_hooks_working() {
    let mut engine = RenderEngine::new(48_000);
    engine
        .load_json(
            r#"{
            "version": "1.0.0",
            "modules": [
                {
                    "id": "code1",
                    "type": "code",
                    "config": {
                        "script": "globalThis.init = function () { graph.addModule('osc_from_legacy', 'oscillator', { waveform: 'sine', frequency: 550.0 }) }"
                    }
                },
                { "id": "dac", "type": "dac" }
            ],
            "connections": []
        }"#,
        )
        .unwrap();

    assert!(wait_for_module(&engine, "osc_from_legacy"));
}
