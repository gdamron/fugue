use super::*;
use crate::{
    AssetSpec, ControlValue, DevelopmentControl, DevelopmentInput, DevelopmentOutput,
    DevelopmentSpec,
};
use std::collections::BTreeMap;

fn voice_development() -> Invention {
    Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("voice".to_string()),
        description: None,
        developments: vec![],
        assets: BTreeMap::new(),
        modules: vec![
            crate::ModuleSpec {
                id: "osc".to_string(),
                module_type: "oscillator".to_string(),
                name: None,
                config: serde_json::json!({"frequency": 220.0}),
            },
            crate::ModuleSpec {
                id: "vca".to_string(),
                module_type: "vca".to_string(),
                name: None,
                config: serde_json::json!({"level": 1.0}),
            },
        ],
        connections: vec![crate::Connection {
            from: "osc".to_string(),
            to: "vca".to_string(),
            from_port: Some("audio".to_string()),
            to_port: Some("audio".to_string()),
        }],
        inputs: vec![DevelopmentInput {
            name: "frequency".to_string(),
            to: "osc".to_string(),
            to_port: "frequency".to_string(),
        }],
        outputs: vec![DevelopmentOutput {
            name: "audio".to_string(),
            from: "vca".to_string(),
            from_port: "audio".to_string(),
        }],
        controls: vec![DevelopmentControl {
            name: "waveform".to_string(),
            module: "osc".to_string(),
            control: "waveform".to_string(),
            range: None,
            target_range: None,
            description: None,
            unit: None,
            scale: None,
            range_missing: None,
        }],
        source_path: None,
    }
}

fn root_invention_with_voice(voice: DevelopmentSpec) -> Invention {
    Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("root".to_string()),
        description: None,
        developments: vec![voice],
        assets: BTreeMap::new(),
        modules: vec![
            crate::ModuleSpec {
                id: "lead".to_string(),
                module_type: "voice".to_string(),
                name: None,
                config: serde_json::Value::Null,
            },
            crate::ModuleSpec {
                id: "dac".to_string(),
                module_type: "dac".to_string(),
                name: None,
                config: serde_json::Value::Null,
            },
        ],
        connections: vec![crate::Connection {
            from: "lead".to_string(),
            to: "dac".to_string(),
            from_port: Some("audio".to_string()),
            to_port: Some("audio".to_string()),
        }],
        inputs: vec![],
        outputs: vec![],
        controls: vec![],
        source_path: None,
    }
}

#[test]
fn builds_inline_development_as_module() {
    let invention = root_invention_with_voice(DevelopmentSpec {
        reference: None,
        name: "voice".to_string(),
        path: None,
        definition: Some(Box::new(voice_development())),
    });

    let builder = InventionBuilder::new(44_100);
    let (runtime, _) = builder.build(invention).unwrap();

    let module = runtime.modules.get("lead").unwrap().module();
    assert!(module.inputs().contains(&"frequency"));
    assert!(module.outputs().contains(&"audio"));

    let surfaces = runtime.control_surfaces.lock().unwrap();
    let controls = surfaces.get("lead").unwrap().controls();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].key, "waveform");
}

#[test]
fn development_controls_alias_internal_surface() {
    let invention = root_invention_with_voice(DevelopmentSpec {
        reference: None,
        name: "voice".to_string(),
        path: None,
        definition: Some(Box::new(voice_development())),
    });

    let builder = InventionBuilder::new(44_100);
    let (runtime, _) = builder.build(invention).unwrap();
    let surface = runtime
        .control_surfaces
        .lock()
        .unwrap()
        .get("lead")
        .cloned()
        .unwrap();

    surface
        .set_control("waveform", ControlValue::String("square".to_string()))
        .unwrap();
    assert_eq!(
        surface.get_control("waveform").unwrap(),
        ControlValue::String("square".to_string())
    );
}

#[test]
fn development_fans_out_exposed_inputs_and_caches_outputs() {
    let development = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("fanout".to_string()),
        description: None,
        developments: vec![],
        assets: BTreeMap::new(),
        modules: vec![
            crate::ModuleSpec {
                id: "full".to_string(),
                module_type: "vca".to_string(),
                name: None,
                config: serde_json::json!({"level": 1.0}),
            },
            crate::ModuleSpec {
                id: "half".to_string(),
                module_type: "vca".to_string(),
                name: None,
                config: serde_json::json!({"level": 0.5}),
            },
        ],
        connections: vec![],
        inputs: vec![
            DevelopmentInput {
                name: "signal".to_string(),
                to: "full".to_string(),
                to_port: "audio".to_string(),
            },
            DevelopmentInput {
                name: "signal".to_string(),
                to: "half".to_string(),
                to_port: "audio".to_string(),
            },
        ],
        outputs: vec![
            DevelopmentOutput {
                name: "full".to_string(),
                from: "full".to_string(),
                from_port: "audio".to_string(),
            },
            DevelopmentOutput {
                name: "half".to_string(),
                from: "half".to_string(),
                from_port: "audio".to_string(),
            },
        ],
        controls: vec![],
        source_path: None,
    };

    let root = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("root".to_string()),
        description: None,
        developments: vec![DevelopmentSpec {
            reference: None,
            name: "fanout".to_string(),
            path: None,
            definition: Some(Box::new(development)),
        }],
        assets: BTreeMap::new(),
        modules: vec![crate::ModuleSpec {
            id: "voice".to_string(),
            module_type: "fanout".to_string(),
            name: None,
            config: serde_json::Value::Null,
        }],
        connections: vec![],
        inputs: vec![],
        outputs: vec![],
        controls: vec![],
        source_path: None,
    };

    let (mut runtime, _) = InventionBuilder::new(44_100).build(root).unwrap();
    let voice = runtime.modules.get_mut("voice").unwrap().module_mut();

    voice.set_input("signal", 0.8).unwrap();
    voice.process(1);

    assert_eq!(voice.get_output("full").unwrap(), 0.8);
    assert_eq!(voice.get_output("half").unwrap(), 0.4);
}

#[test]
fn resolves_relative_development_paths() {
    let unique = format!(
        "fugue-development-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).unwrap();

    let development_path = dir.join("voice.json");
    std::fs::write(&development_path, voice_development().to_json().unwrap()).unwrap();

    let root = root_invention_with_voice(DevelopmentSpec {
        reference: None,
        name: "voice".to_string(),
        path: Some("voice.json".to_string()),
        definition: None,
    });
    let root_path = dir.join("root.json");
    std::fs::write(&root_path, root.to_json().unwrap()).unwrap();

    let invention = Invention::from_file(&root_path.to_string_lossy()).unwrap();
    let builder = InventionBuilder::new(44_100);
    let (runtime, _) = builder.build(invention).unwrap();

    assert!(runtime.modules.contains_key("lead"));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn resolves_relative_asset_refs_in_module_configs() {
    let unique = format!(
        "fugue-asset-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).unwrap();

    std::fs::write(
        dir.join("score.json"),
        r#"{"root_note":48,"cells":[[{"note":0},{"note":null}],[{"note":12}]]}"#,
    )
    .unwrap();

    let mut assets = BTreeMap::new();
    assets.insert(
        "score".to_string(),
        AssetSpec {
            path: "score.json".to_string(),
        },
    );
    let root = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("asset root".to_string()),
        description: None,
        developments: vec![],
        assets,
        modules: vec![
            crate::ModuleSpec {
                id: "seq".to_string(),
                module_type: "cell_sequencer".to_string(),
                name: None,
                config: serde_json::json!({
                    "root_note": { "$asset": "score", "path": "/root_note" },
                    "cells": { "$asset": "score", "path": "/cells" },
                }),
            },
            crate::ModuleSpec {
                // A script's own parameters: an asset nested in an array.
                id: "notes".to_string(),
                module_type: "code".to_string(),
                name: None,
                config: serde_json::json!({
                    "params": {
                        "metadata": [{ "source": { "$asset": "score", "path": "/root_note" } }]
                    }
                }),
            },
        ],
        connections: vec![],
        inputs: vec![],
        outputs: vec![],
        controls: vec![],
        source_path: None,
    };
    let root_path = dir.join("root.json");
    std::fs::write(&root_path, root.to_json().unwrap()).unwrap();

    let invention = Invention::from_file(&root_path.to_string_lossy()).unwrap();
    let (runtime, _) = InventionBuilder::new(44_100).build(invention).unwrap();
    let state = runtime.state.lock().unwrap();
    let config = &state.modules.get("seq").unwrap().config;

    assert_eq!(config["root_note"], 48);
    assert_eq!(config["cells"].as_array().unwrap().len(), 2);
    let config = &state.modules.get("notes").unwrap().config;
    assert_eq!(config["params"]["metadata"][0]["source"], 48);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn builds_sample_player_from_package_asset_ref() {
    let tmp = tempfile::tempdir().unwrap();
    let packs = tmp.path().join("packs");
    let pack_dir = packs.join("fugue.test.kit").join("1.0.0");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::write(
        pack_dir.join("fugue.pkg.json"),
        r#"{"id":"fugue.test.kit","version":"1.0.0","kind":"sample-pack"}"#,
    )
    .unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(pack_dir.join("kick.wav"), spec).unwrap();
    writer.write_sample(i16::MAX / 2).unwrap();
    writer.finalize().unwrap();

    let inv_dir = tmp.path().join("song");
    std::fs::create_dir_all(&inv_dir).unwrap();
    let root_path = inv_dir.join("groove.json");
    std::fs::write(
        &root_path,
        r#"{
            "modules": [
                {
                    "id": "kick",
                    "type": "sample_player",
                    "config": { "asset": "fugue.test.kit@1.0.0:kick.wav" }
                }
            ],
            "connections": []
        }"#,
    )
    .unwrap();

    crate::pkg::audio_asset::with_packs_dir(&packs, || {
        let invention = Invention::from_file(&root_path.to_string_lossy()).unwrap();
        let (runtime, _) = InventionBuilder::new(44_100).build(invention).unwrap();

        // The built module's config carries the resolved cache path...
        let state = runtime.state.lock().unwrap();
        let config = &state.modules.get("kick").unwrap().config;
        assert_eq!(
            config["asset"],
            pack_dir.join("kick.wav").to_string_lossy().as_ref()
        );
        // ...while the retained document keeps the authored, portable ref.
        let document = state.document.as_ref().unwrap();
        assert_eq!(
            document.modules[0].config["asset"],
            "fugue.test.kit@1.0.0:kick.wav"
        );
    });

    // The resolution was recorded beside the invention file.
    let lock = crate::pkg::Lockfile::read(&inv_dir.join(crate::pkg::LOCKFILE_NAME)).unwrap();
    let entry = &lock.packages["fugue.test.kit"];
    assert_eq!(entry.version, "1.0.0");
    assert!(entry.integrity.starts_with("sha256:"));
}

#[test]
fn text_assets_resolve_as_string_values() {
    let unique = format!(
        "fugue-text-asset-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).unwrap();

    let script_body = "function init() {}\nreturn { init };\n";
    let prompt_body = "# Conductor\n\nReturn JSON only.\n";
    std::fs::write(dir.join("voice.js"), script_body).unwrap();
    std::fs::write(dir.join("prompt.md"), prompt_body).unwrap();

    let mut assets = BTreeMap::new();
    assets.insert(
        "voice_script".to_string(),
        AssetSpec {
            path: "voice.js".to_string(),
        },
    );
    assets.insert(
        "conductor_prompt".to_string(),
        AssetSpec {
            path: "prompt.md".to_string(),
        },
    );
    let root = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("text assets".to_string()),
        description: None,
        developments: vec![],
        assets,
        modules: vec![
            crate::ModuleSpec {
                id: "voice".to_string(),
                module_type: "code".to_string(),
                name: None,
                config: serde_json::json!({
                    "script": { "$asset": "voice_script" },
                    "tick_rate": 0.0,
                    "enabled": false
                }),
            },
            crate::ModuleSpec {
                id: "conductor".to_string(),
                module_type: "agent".to_string(),
                name: None,
                config: serde_json::json!({
                    "prompt": { "$asset": "conductor_prompt" },
                    "enabled": false
                }),
            },
        ],
        connections: vec![],
        inputs: vec![],
        outputs: vec![],
        controls: vec![],
        source_path: None,
    };
    let root_path = dir.join("root.json");
    std::fs::write(&root_path, root.to_json().unwrap()).unwrap();

    let invention = Invention::from_file(&root_path.to_string_lossy()).unwrap();
    let (runtime, _) = InventionBuilder::new(44_100).build(invention).unwrap();
    let state = runtime.state.lock().unwrap();

    let voice_config = &state.modules.get("voice").unwrap().config;
    assert_eq!(
        voice_config["script"],
        serde_json::Value::String(script_body.to_string())
    );

    let conductor_config = &state.modules.get("conductor").unwrap().config;
    assert_eq!(
        conductor_config["prompt"],
        serde_json::Value::String(prompt_body.to_string())
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn asset_ref_errors_on_missing_pointer() {
    let mut assets = HashMap::new();
    assets.insert("score".to_string(), serde_json::json!({"cells": []}));

    let error = resolve_asset_refs(
        &serde_json::json!({ "$asset": "score", "path": "/missing" }),
        &assets,
    )
    .unwrap_err()
    .to_string();

    assert!(error.contains("does not contain JSON Pointer '/missing'"));
}

#[test]
fn supports_nested_developments() {
    let inner = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("inner".to_string()),
        description: None,
        developments: vec![],
        assets: BTreeMap::new(),
        modules: vec![crate::ModuleSpec {
            id: "osc".to_string(),
            module_type: "oscillator".to_string(),
            name: None,
            config: serde_json::json!({"frequency": 440.0}),
        }],
        connections: vec![],
        inputs: vec![],
        outputs: vec![DevelopmentOutput {
            name: "audio".to_string(),
            from: "osc".to_string(),
            from_port: "audio".to_string(),
        }],
        controls: vec![],
        source_path: None,
    };
    let outer = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("outer".to_string()),
        description: None,
        developments: vec![DevelopmentSpec {
            reference: None,
            name: "inner_voice".to_string(),
            path: None,
            definition: Some(Box::new(inner)),
        }],
        assets: BTreeMap::new(),
        modules: vec![crate::ModuleSpec {
            id: "voice".to_string(),
            module_type: "inner_voice".to_string(),
            name: None,
            config: serde_json::Value::Null,
        }],
        connections: vec![],
        inputs: vec![],
        outputs: vec![DevelopmentOutput {
            name: "audio".to_string(),
            from: "voice".to_string(),
            from_port: "audio".to_string(),
        }],
        controls: vec![],
        source_path: None,
    };
    let root = root_invention_with_voice(DevelopmentSpec {
        reference: None,
        name: "voice".to_string(),
        path: None,
        definition: Some(Box::new(outer)),
    });

    let builder = InventionBuilder::new(44_100);
    let (runtime, _) = builder.build(root).unwrap();

    assert!(runtime.modules.contains_key("lead"));
}

/// A development may list the same control key several times to fan a write
/// out across internal modules — the explicit-list equivalent of a bank-wide
/// knob (e.g. one `decay` reaching every voice of a divisi bank).
#[test]
fn duplicate_development_control_keys_fan_out_writes() {
    let development = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("bank".to_string()),
        description: None,
        developments: vec![],
        assets: BTreeMap::new(),
        modules: vec![
            crate::ModuleSpec {
                id: "env_a".to_string(),
                module_type: "adsr".to_string(),
                name: None,
                config: serde_json::json!({"decay": 0.1}),
            },
            crate::ModuleSpec {
                id: "env_b".to_string(),
                module_type: "adsr".to_string(),
                name: None,
                config: serde_json::json!({"decay": 0.1}),
            },
        ],
        connections: vec![],
        inputs: vec![DevelopmentInput {
            name: "gate".to_string(),
            to: "env_a".to_string(),
            to_port: "gate".to_string(),
        }],
        outputs: vec![DevelopmentOutput {
            name: "audio".to_string(),
            from: "env_a".to_string(),
            from_port: "envelope".to_string(),
        }],
        controls: vec![
            DevelopmentControl {
                name: "decay".to_string(),
                module: "env_a".to_string(),
                control: "decay".to_string(),
                range: None,
                target_range: None,
                description: None,
                unit: None,
                scale: None,
                range_missing: None,
            },
            DevelopmentControl {
                name: "decay".to_string(),
                module: "env_b".to_string(),
                control: "decay".to_string(),
                range: None,
                target_range: None,
                description: None,
                unit: None,
                scale: None,
                range_missing: None,
            },
        ],
        source_path: None,
    };
    let root = root_invention_with_voice(DevelopmentSpec {
        reference: None,
        name: "voice".to_string(),
        path: None,
        definition: Some(Box::new(development)),
    });

    let builder = InventionBuilder::new(44_100);
    let (runtime, _) = builder.build(root).unwrap();
    let surface = runtime
        .control_surfaces
        .lock()
        .unwrap()
        .get("lead")
        .cloned()
        .unwrap();

    // The key lists once, and a write reaches every aliased module. Reading
    // back through the surface sees the shared value.
    let listed = surface.controls();
    assert_eq!(
        listed.iter().filter(|meta| meta.key == "decay").count(),
        1,
        "a fanned-out key should be listed once"
    );
    surface
        .set_control("decay", ControlValue::Number(2.5))
        .unwrap();
    assert_eq!(
        surface.get_control("decay").unwrap(),
        ControlValue::Number(2.5)
    );
}

/// Two instances of a development that itself nests a development: the
/// second instance's nested builder works on a fresh registry snapshot, so
/// the inner development must be re-registered even though the shared
/// build-chain guard has already seen its name (regression: the second
/// piano_bank in an invention failed with "Unknown module type").
#[test]
fn multiple_instances_of_nested_developments_build() {
    let inner = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("inner".to_string()),
        description: None,
        developments: vec![],
        assets: BTreeMap::new(),
        modules: vec![crate::ModuleSpec {
            id: "osc".to_string(),
            module_type: "oscillator".to_string(),
            name: None,
            config: serde_json::json!({"frequency": 440.0}),
        }],
        connections: vec![],
        inputs: vec![],
        outputs: vec![DevelopmentOutput {
            name: "audio".to_string(),
            from: "osc".to_string(),
            from_port: "audio".to_string(),
        }],
        controls: vec![],
        source_path: None,
    };
    let outer = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("outer".to_string()),
        description: None,
        developments: vec![DevelopmentSpec {
            reference: None,
            name: "inner_voice".to_string(),
            path: None,
            definition: Some(Box::new(inner)),
        }],
        assets: BTreeMap::new(),
        modules: vec![crate::ModuleSpec {
            id: "voice".to_string(),
            module_type: "inner_voice".to_string(),
            name: None,
            config: serde_json::Value::Null,
        }],
        connections: vec![],
        inputs: vec![],
        outputs: vec![DevelopmentOutput {
            name: "audio".to_string(),
            from: "voice".to_string(),
            from_port: "audio".to_string(),
        }],
        controls: vec![],
        source_path: None,
    };

    let root = Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        keywords: Vec::new(),
        title: Some("root".to_string()),
        description: None,
        developments: vec![DevelopmentSpec {
            reference: None,
            name: "outer_voice".to_string(),
            path: None,
            definition: Some(Box::new(outer)),
        }],
        assets: BTreeMap::new(),
        modules: vec![
            crate::ModuleSpec {
                id: "a".to_string(),
                module_type: "outer_voice".to_string(),
                name: None,
                config: serde_json::Value::Null,
            },
            crate::ModuleSpec {
                id: "b".to_string(),
                module_type: "outer_voice".to_string(),
                name: None,
                config: serde_json::Value::Null,
            },
        ],
        connections: vec![],
        inputs: vec![],
        outputs: vec![],
        controls: vec![],
        source_path: None,
    };

    let builder = InventionBuilder::new(44_100);
    let (runtime, _) = builder.build(root).unwrap();
    assert!(runtime.modules.contains_key("a"));
    assert!(runtime.modules.contains_key("b"));
}

/// A nested development is built from the definition loaded with the
/// document, not read from disk again each time its parent builds: a live
/// edit, or a check of one, must not depend on files changed since load.
#[test]
fn nested_developments_build_from_the_definitions_loaded_with_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let inner_path = dir.path().join("inner.json");
    let inner = serde_json::json!({
        "version": "1.0.0",
        "modules": [{"id": "osc", "type": "oscillator", "config": {"frequency": 440.0}}],
        "connections": [],
        "outputs": [{"name": "audio", "from": "osc", "from_port": "audio"}]
    });
    std::fs::write(&inner_path, inner.to_string()).unwrap();
    let root: Invention = serde_json::from_value(serde_json::json!({
        "version": "1.0.0",
        "developments": [{
            "name": "outer_voice",
            "definition": {
                "version": "1.0.0",
                "developments": [{"name": "inner_voice", "path": inner_path}],
                "modules": [{"id": "voice", "type": "inner_voice"}],
                "connections": [],
                "outputs": [{"name": "audio", "from": "voice", "from_port": "audio"}]
            }
        }],
        "modules": [{"id": "a", "type": "outer_voice"}],
        "connections": []
    }))
    .unwrap();
    let (runtime, _) = InventionBuilder::new(44_100).build(root).unwrap();

    std::fs::remove_file(&inner_path).unwrap();
    for registry in [runtime.registry.clone(), runtime.registry.for_validation()] {
        let built = registry.build("outer_voice", 44_100, &serde_json::Value::Null);
        assert!(built.is_ok(), "{:?}", built.err().map(|e| e.to_string()));
    }
}

/// Two sibling developments may each declare a different nested development
/// under the same alias; each builds from its own declaration.
#[test]
fn sibling_developments_build_their_own_nested_declarations() {
    let voice = |output: &str, frequency: f64| {
        serde_json::json!({
            "name": "voice",
            "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "osc", "type": "oscillator", "config": { "frequency": frequency } }],
                "connections": [],
                "outputs": [{ "name": output, "from": "osc", "from_port": "audio" }]
            }
        })
    };
    let wrapper = |output: &str, frequency: f64| {
        serde_json::json!({
            "version": "1.0.0",
            "developments": [voice(output, frequency)],
            "modules": [{ "id": "v", "type": "voice" }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "v", "from_port": output }]
        })
    };
    let root: Invention = serde_json::from_value(serde_json::json!({
        "version": "1.0.0",
        "developments": [
            { "name": "low", "definition": wrapper("low_out", 110.0) },
            { "name": "high", "definition": wrapper("high_out", 880.0) }
        ],
        "modules": [{ "id": "a", "type": "low" }, { "id": "b", "type": "high" }],
        "connections": []
    }))
    .unwrap();
    let (runtime, _) = InventionBuilder::new(44_100).build(root).unwrap();
    for (id, registry) in [
        ("low", runtime.registry.clone()),
        ("high", runtime.registry.clone()),
    ] {
        let built = registry.build(id, 44_100, &serde_json::Value::Null);
        assert!(
            built.is_ok(),
            "{id}: {:?}",
            built.err().map(|e| e.to_string())
        );
    }
}

/// A development whose alias an enclosing scope already registered keeps
/// the inherited factory, so its own declaration is never read: a missing
/// file there does not fail the load.
#[test]
fn a_shadowed_nested_declaration_is_never_read() {
    let root: Invention = serde_json::from_value(serde_json::json!({
        "version": "1.0.0",
        "developments": [
            {
                "name": "tone",
                "definition": {
                    "version": "1.0.0",
                    "modules": [{ "id": "osc", "type": "oscillator" }],
                    "connections": [],
                    "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }]
                }
            },
            {
                "name": "wrapper",
                "definition": {
                    "version": "1.0.0",
                    "developments": [{ "name": "tone", "path": "/no/such/tone.json" }],
                    "modules": [{ "id": "t", "type": "tone" }],
                    "connections": [],
                    "outputs": [{ "name": "audio", "from": "t", "from_port": "audio" }]
                }
            }
        ],
        "modules": [{ "id": "w", "type": "wrapper" }],
        "connections": []
    }))
    .unwrap();
    let built = InventionBuilder::new(44_100).build(root);
    assert!(built.is_ok(), "{:?}", built.err().map(|e| e.to_string()));
}
