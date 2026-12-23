use super::*;

#[test]
fn index_does_not_construct_factories() {
    struct Unbuildable;
    impl crate::ModuleFactory for Unbuildable {
        fn type_id(&self) -> &'static str {
            "unbuildable"
        }
        fn build(
            &self,
            _: u32,
            _: &serde_json::Value,
        ) -> Result<crate::ModuleBuildResult, Box<dyn std::error::Error>> {
            panic!("a terse index must never build a module")
        }
    }
    let mut registry = ModuleRegistry::new();
    registry.register(Unbuildable);
    let index = ModuleTypeIndex::from_registry(&registry, RegistryScope::Running, None).unwrap();
    assert_eq!(index.types, ["unbuildable"]);
    for n in 0..MAX_DISCOVERY_TYPES {
        registry.register_boxed(format!("unbuildable_{n}"), std::sync::Arc::new(Unbuildable));
    }
    let error = ModuleTypeList::from_registry(
        &registry,
        48_000,
        RegistryScope::Running,
        &ModuleTypeQuery {
            detail: TypeDetail::Full,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.code, RpcErrorCode::ResponseTooLarge);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sink_inspection_does_not_overwrite_files_or_launch_streaming() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing.wav");
    std::fs::write(&path, b"preserve existing recording").unwrap();
    let registry = ModuleRegistry::default().for_inspection();
    let result = registry
        .build(
            "audio_file_sink",
            48_000,
            &serde_json::json!({"path": path}),
        )
        .unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"preserve existing recording"
    );
    assert!(result.module.module().inputs().contains(&"audio_left"));
    assert!(result.control_surface.is_none());
    // A nonexistent executable proves that inspection never starts or even
    // probes ffmpeg. Both sinks validate config without activating outputs.
    for (name, config) in [
        (
            "rtmp_sink",
            serde_json::json!({"url": "rtmp://localhost/live/test", "resolution": "1280x720", "ffmpeg_path": "/nonexistent/ffmpeg"}),
        ),
        (
            "youtube_sink",
            serde_json::json!({"stream_key": "inspection-test", "ffmpeg_path": "/nonexistent/ffmpeg"}),
        ),
    ] {
        let result = registry.build(name, 48_000, &config).unwrap();
        assert!(result.module.module().outputs().contains(&"audio_right"));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn development_inspection_preserves_nested_sink_safety() {
    use crate::invention::development::DevelopmentFactory;
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("must-not-be-created.wav");
    let definition = serde_json::from_value(serde_json::json!({
        "version": "1.0.0",
        "modules": [{"id": "recorder", "type": "audio_file_sink", "config": {"path": path}}],
        "connections": [],
        "inputs": [{"name": "audio", "to": "recorder", "to_port": "audio"}],
        "outputs": [{"name": "audio", "from": "recorder", "from_port": "audio"}]
    }))
    .unwrap();
    let mut registry = ModuleRegistry::default();
    let factory = DevelopmentFactory {
        name: "recorder_development".into(),
        definition,
        registry: registry.clone(),
        registered: Arc::new(Mutex::new(Default::default())),
        loaded: Default::default(),
        held_starts: Default::default(),
        probed: Default::default(),
        config_keys: Default::default(),
    };
    registry.register_boxed("recorder_development", Arc::new(factory));
    let result = registry
        .for_inspection()
        .build("recorder_development", 48_000, &serde_json::Value::Null)
        .unwrap();
    assert_eq!(result.module.module().inputs(), ["audio"]);
    assert_eq!(result.module.module().outputs(), ["audio"]);
    assert!(!path.exists());
}

#[test]
fn exact_filters_are_sorted_deduplicated_and_validated() {
    let registry = ModuleRegistry::default();
    let names = ["mixer".into(), "divisi".into(), "mixer".into()];
    let index =
        ModuleTypeIndex::from_registry(&registry, RegistryScope::Builtins, Some(&names)).unwrap();
    assert_eq!(index.types, ["divisi", "mixer"]);
    for (names, code) in [
        (vec![], RpcErrorCode::InvalidRequest),
        (
            vec!["mixer".into(); MAX_DISCOVERY_TYPES + 1],
            RpcErrorCode::InvalidRequest,
        ),
        (
            vec!["mixer".into(), "unknown".into()],
            RpcErrorCode::UnknownModuleType,
        ),
    ] {
        assert_eq!(
            ModuleTypeIndex::from_registry(&registry, RegistryScope::Builtins, Some(&names))
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn selector_and_config_limits_are_explicit() {
    let too_long = DescribeModuleQuery {
        module_type: Some("x".repeat(257)),
        ..Default::default()
    };
    assert_eq!(
        too_long.validate().unwrap_err().code,
        RpcErrorCode::InvalidRequest
    );
    let too_large = DescribeModuleQuery {
        module_type: Some("code".into()),
        config: Some(serde_json::json!({"script":"x".repeat(16_384)})),
        ..Default::default()
    };
    assert_eq!(
        too_large.validate().unwrap_err().code,
        RpcErrorCode::InvalidRequest
    );
}

#[test]
fn discovery_response_versions_do_not_collide_with_rpc_envelopes() {
    let registry = ModuleRegistry::default();
    let discovery = ModuleTypeList::from_registry(
        &registry,
        48_000,
        RegistryScope::Builtins,
        &ModuleTypeQuery::default(),
    )
    .unwrap();
    let description = ModuleDescription::from_registry(
        &registry,
        48_000,
        RegistryScope::Builtins,
        &DescribeModuleQuery {
            module_type: Some("mixer".into()),
            ..Default::default()
        },
    )
    .unwrap();
    for payload in [
        super::super::RpcResponsePayload::ModuleTypes { discovery },
        super::super::RpcResponsePayload::ModuleDescription { description },
    ] {
        let response = super::super::RpcResponse::ok(Some("discovery".into()), payload);
        let encoded = serde_json::to_string(&response).unwrap();
        assert_eq!(
            serde_json::from_str::<super::super::RpcResponse>(&encoded).unwrap(),
            response
        );
    }
}

#[test]
fn oversized_results_are_errors() {
    let error = check_discovery_size(&"x".repeat(MAX_DISCOVERY_RESPONSE_BYTES)).unwrap_err();
    assert_eq!(error.code, RpcErrorCode::ResponseTooLarge);
}
