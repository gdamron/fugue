//! What the packages in a manifest's `deps` are held to as content loads.

use super::test_support::{roots, write_bytes, write_json};
use super::*;
use crate::pkg::lock::{with_governing, FrozenLock};
use crate::pkg::{compute_integrity, LockSource, LockedPackage, Lockfile, LOCKFILE_NAME};
use serde_json::json;

fn instrument(developments: serde_json::Value, module: serde_json::Value) -> serde_json::Value {
    let port = match module["type"].as_str() {
        Some("sample_player") => "audio_left",
        _ => "audio",
    };
    json!({"developments": developments, "modules": [module], "connections": [],
        "outputs": [{"name": "audio", "from": "m", "from_port": port}]})
}

fn tone() -> serde_json::Value {
    instrument(json!([]), json!({"id": "m", "type": "oscillator"}))
}

/// Installs `id`@1.0.0, a development depending on `deps`.
fn install(
    roots: &ContentRoots,
    id: &str,
    deps: &[&str],
    document: &serde_json::Value,
) -> (PathBuf, ContentRef) {
    let dir = roots.packages.join(id).join("1.0.0");
    write_json(
        &dir.join("fugue.pkg.json"),
        &json!({"id": id, "version": "1.0.0", "kind": "development", "license": "MIT",
            "authors": [{"name": "Test"}], "targets": ["external-agent"], "deps": deps,
            "entry": {"development": "voice.json"}}),
    );
    write_json(&dir.join("voice.json"), document);
    let reference = ContentRef::Package {
        package: id.into(),
        version: "1.0.0".into(),
    };
    (dir, reference)
}

#[test]
fn a_dependency_is_held_to_the_lock_after_another_imported_a_file() {
    let (temp, roots) = roots();
    let importing = instrument(
        json!([{"name": "part", "path": "part.json"}]),
        json!({"id": "m", "type": "part"}),
    );
    let (first, _) = install(&roots, "fugue.test.first", &[], &importing);
    write_json(&first.join("part.json"), &tone());
    let (second, _) = install(&roots, "fugue.test.second", &[], &tone());
    let deps = ["fugue.test.first@=1.0.0", "fugue.test.second@=1.0.0"];
    let (_, entry) = install(&roots, "fugue.test.entry", &deps, &tone());

    let mut lockfile = Lockfile::new();
    let locked = LockedPackage {
        version: "1.0.0".into(),
        kind: "development".into(),
        source: LockSource::Registry {
            id: "fugue.test.second".into(),
            version: "1.0.0".into(),
        },
        integrity: compute_integrity(&second).unwrap(),
        path: second.clone(),
        dependencies: Vec::new(),
        files: Default::default(),
    };
    lockfile.upsert("fugue.test.second", locked);
    // Not beside the packages, where the catalog would find it by itself.
    let path = temp.path().join("session").join(LOCKFILE_NAME);
    write_bytes(&path, &lockfile.to_bytes().unwrap());
    let lock = FrozenLock::find(&[path], &roots.packages).unwrap().unwrap();
    with_governing(lock, || {
        roots.load_development(&entry).unwrap();
        let mut edited = tone();
        edited["modules"][0]["config"] = json!({"frequency": 330.0});
        write_json(&second.join("voice.json"), &edited);
        let error = roots.load_development(&entry).unwrap_err();
        assert_eq!(error.code, "integrity_mismatch", "{error}");
    });
}

#[test]
fn package_audio_loads_only_from_a_package_the_manifest_declares() {
    let (_temp, roots) = roots();
    let kit = roots.packages.join("fugue.test.kit/1.0.0");
    write_json(
        &kit.join("fugue.pkg.json"),
        &json!({"id": "fugue.test.kit", "version": "1.0.0", "kind": "sample-pack",
            "license": "CC0-1.0", "authors": [{"name": "Test"}], "targets": ["external-agent"],
            "entry": {"samples": "samples.json"}}),
    );
    write_bytes(&kit.join("a.wav"), b"audio");
    let playing = instrument(
        json!([]),
        json!({"id": "m", "type": "sample_player", "config": {"asset": "fugue.test.kit@1.0.0:a.wav"}}),
    );
    let deps = ["fugue.test.kit@=1.0.0"];
    let (_, declared) = install(&roots, "fugue.test.declared", &deps, &playing);
    roots.load_development(&declared).unwrap();

    let (_, undeclared) = install(&roots, "fugue.test.undeclared", &[], &playing);
    let error = roots.load_development(&undeclared).unwrap_err();
    assert_eq!(error.code, "dependency_not_found");
    assert!(error.message.contains("must be declared"), "{error}");
}
