//! `wasm_module` as a document asks for it.

use serde_json::{json, Value};

use super::{fixture, WasmModuleFactory, WasmModuleHandle};
use crate::ModuleFactory;

#[test]
fn a_manifest_builds_its_module_with_a_handle_to_play_or_to_check() {
    let config = json!({ "manifest": fixture::manifest_path() });
    for build in [
        WasmModuleFactory::build,
        WasmModuleFactory::build_for_validation,
    ] {
        let mut built = build(&WasmModuleFactory, 48_000, &config).unwrap();
        assert!(built.sink.is_none());
        let module = built.module.module_mut();
        assert_eq!(module.name(), "FixtureOscillator");
        assert!(module.process(64));
        let [(name, handle)] = built.handles.as_slice() else {
            panic!("one handle");
        };
        assert_eq!(name, "handle");
        let handle = handle.downcast_ref::<WasmModuleHandle>().unwrap();
        assert_eq!(handle.failure(), None);
    }
    // Inspecting one would run it.
    let inspected = WasmModuleFactory.build_for_inspection(48_000, &config);
    assert!(inspected.is_err());
}

#[test]
fn a_config_without_a_manifest_it_can_read_is_refused() {
    let refusal = |config: Value| {
        let built = WasmModuleFactory.build(48_000, &config);
        built.err().expect("refused").to_string()
    };
    let missing = "wasm_module config requires a `manifest` path";
    assert_eq!(refusal(json!({})), missing);
    assert_eq!(refusal(json!({ "manifest": null })), missing);
    assert_eq!(
        refusal(json!({ "manifest": 7 })),
        "wasm_module config 'manifest' expects text, got 7"
    );
    assert!(!refusal(json!({ "manifest": "no/such/fugue-module.json" })).is_empty());
}
