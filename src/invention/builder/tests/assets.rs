use super::*;
use std::collections::HashMap;

/// Loads `root` from a file in `dir` and builds it.
fn build_in(dir: &std::path::Path, root: Value) -> crate::InventionRuntime {
    let path = dir.join("root.json");
    std::fs::write(&path, root.to_string()).unwrap();
    build(Invention::from_file(&path.to_string_lossy()).unwrap())
}

#[test]
fn resolves_relative_asset_refs_in_module_configs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("score.json"),
        r#"{"root_note":48,"cells":[[{"note":0},{"note":null}],[{"note":12}]]}"#,
    )
    .unwrap();
    let runtime = build_in(
        dir.path(),
        json!({
            "assets": { "score": { "path": "score.json" } },
            "modules": [
                { "id": "seq", "type": "cell_sequencer", "config": {
                    "root_note": { "$asset": "score", "path": "/root_note" },
                    "cells": { "$asset": "score", "path": "/cells" }
                } },
                // A script's own parameters: an asset nested in an array.
                { "id": "notes", "type": "code", "config": { "params": {
                    "metadata": [{ "source": { "$asset": "score", "path": "/root_note" } }]
                } } }
            ],
            "connections": []
        }),
    );

    let state = runtime.state.lock().unwrap();
    let config = &state.modules["seq"].config;
    assert_eq!(config["root_note"], 48);
    assert_eq!(config["cells"].as_array().unwrap().len(), 2);
    let config = &state.modules["notes"].config;
    assert_eq!(config["params"]["metadata"][0]["source"], 48);
}

#[test]
fn text_assets_resolve_as_string_values() {
    let dir = tempfile::tempdir().unwrap();
    let script = "function init() {}\nreturn { init };\n";
    let prompt = "# Conductor\n\nReturn JSON only.\n";
    std::fs::write(dir.path().join("voice.js"), script).unwrap();
    std::fs::write(dir.path().join("prompt.md"), prompt).unwrap();
    let runtime = build_in(
        dir.path(),
        json!({
            "assets": { "script": { "path": "voice.js" }, "prompt": { "path": "prompt.md" } },
            "modules": [
                { "id": "voice", "type": "code", "config": {
                    "script": { "$asset": "script" }, "tick_rate": 0.0, "enabled": false
                } },
                { "id": "conductor", "type": "agent", "config": {
                    "prompt": { "$asset": "prompt" }, "enabled": false
                } }
            ],
            "connections": []
        }),
    );

    let state = runtime.state.lock().unwrap();
    assert_eq!(state.modules["voice"].config["script"], script);
    assert_eq!(state.modules["conductor"].config["prompt"], prompt);
}

#[test]
fn asset_ref_errors_on_missing_pointer() {
    let mut assets = HashMap::new();
    assets.insert("score".to_string(), json!({"cells": []}));

    let error = resolve_asset_refs(&json!({ "$asset": "score", "path": "/missing" }), &assets)
        .unwrap_err()
        .to_string();

    assert!(error.contains("does not contain JSON Pointer '/missing'"));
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
