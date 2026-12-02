//! A hash-pinned sample pack as every host reads it: the manifest's
//! attribution line, the listing's license and credit, and a lock entry that
//! names each installed file's hash.

use fugue::pkg::sample_pack::pinned;
use fugue::{
    compute_file_hashes, compute_integrity, LockSource, LockedPackage, Lockfile, ModuleRegistry,
    PackageList, PackageListQuery,
};
use serde_json::json;
use std::path::Path;

fn manifest(id: &str, attribution: Option<&str>) -> serde_json::Value {
    let mut manifest = json!({
        "id": id, "version": "1.0.0", "kind": "sample-pack", "license": "CC-BY-3.0",
        "authors": [{"name": "Fixture Maker"}], "targets": ["in-graph-agent"],
        "entry": {"samples": "samples.json"}
    });
    if let Some(line) = attribution {
        manifest["attribution"] = json!(line);
    }
    manifest
}

fn write_pack(root: &Path, id: &str, attribution: Option<&str>) {
    std::fs::create_dir_all(root.join("samples")).unwrap();
    std::fs::write(root.join("samples/tone.wav"), b"RIFF tone").unwrap();
    std::fs::write(
        root.join("fugue.pkg.json"),
        manifest(id, attribution).to_string(),
    )
    .unwrap();
    std::fs::write(
        root.join("samples.json"),
        json!({"license": "CC-BY-3.0", "sample_rate": [48000], "files": [
            {"path": "samples/tone.wav", "size": 9,
             "sha256": "0f4f1b3d1f7a5e26b7bde0d1a19cf09e1b2f5f87c5e3f5d6fbf9ae1bfa6b2c51"}
        ]})
        .to_string(),
    )
    .unwrap();
}

#[test]
fn the_attribution_line_reads_back_and_must_be_one_line() {
    let line = "Test Tones by Fixture Maker";
    let parsed = fugue::pkg::parse_str(&manifest("fugue.test.tones", Some(line)).to_string())
        .expect("a manifest with a credit line");
    assert_eq!(parsed.attribution.as_deref(), Some(line));
    let written = serde_json::to_value(&parsed).unwrap();
    assert_eq!(written["attribution"], line);

    let without = fugue::pkg::parse_str(&manifest("fugue.test.tones", None).to_string()).unwrap();
    assert!(serde_json::to_value(&without)
        .unwrap()
        .get("attribution")
        .is_none());

    for bad in ["", "   ", "two\nlines", "carriage\rreturn"] {
        let error = fugue::pkg::parse_str(&manifest("fugue.test.tones", Some(bad)).to_string())
            .expect_err("not one line");
        assert!(
            error.to_string().contains("attribution"),
            "{bad:?}: {error}"
        );
    }
}

#[test]
fn the_listing_gives_each_package_s_license_and_credit() {
    let packs = tempfile::tempdir().unwrap();
    write_pack(
        &packs.path().join("fugue.test.tones/1.0.0"),
        "fugue.test.tones",
        Some("Test Tones by Fixture Maker"),
    );
    write_pack(
        &packs.path().join("fugue.test.plain/1.0.0"),
        "fugue.test.plain",
        None,
    );
    let page = PackageList::local(
        &ModuleRegistry::default(),
        packs.path(),
        &PackageListQuery::default(),
    )
    .unwrap();
    let entry = |id: &str| page.packages.iter().find(|p| p.id == id).unwrap().clone();
    let tones = entry("fugue.test.tones");
    assert_eq!(tones.license.as_deref(), Some("CC-BY-3.0"));
    assert_eq!(
        tones.attribution.as_deref(),
        Some("Test Tones by Fixture Maker")
    );
    let plain = serde_json::to_value(entry("fugue.test.plain")).unwrap();
    assert_eq!(plain["license"], "CC-BY-3.0");
    assert!(plain.get("attribution").is_none(), "{plain}");
    let builtin = serde_json::to_value(entry("builtin")).unwrap();
    assert!(builtin.get("license").is_none(), "{builtin}");
}

#[test]
fn a_lock_entry_names_each_file_s_hash_and_old_entries_keep_their_bytes() {
    let packs = tempfile::tempdir().unwrap();
    let root = packs.path().join("fugue.test.tones/1.0.0");
    write_pack(&root, "fugue.test.tones", None);

    let (integrity, files) = compute_file_hashes(&root).unwrap();
    assert_eq!(integrity, compute_integrity(&root).unwrap());
    let paths: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(
        paths,
        ["fugue.pkg.json", "samples.json", "samples/tone.wav"]
    );
    let tone = &files["samples/tone.wav"];
    assert!(
        tone.strip_prefix("sha256:")
            .is_some_and(pinned::is_sha256_hex),
        "{tone}"
    );

    let entry = |files| LockedPackage {
        version: "1.0.0".into(),
        kind: "sample-pack".into(),
        source: LockSource::Registry {
            id: "fugue.test.tones".into(),
            version: "1.0.0".into(),
        },
        integrity: integrity.clone(),
        path: root.clone(),
        dependencies: Vec::new(),
        files,
    };
    let mut lock = Lockfile::new();
    lock.upsert("fugue.test.tones", entry(files.clone()));
    let bytes = lock.to_bytes().unwrap();
    let read = Lockfile::from_slice(&bytes).unwrap();
    assert_eq!(read.packages["fugue.test.tones"].files, files);
    lock.verify(packs.path())
        .expect("the files still hash as locked");

    // An entry with no file hashes writes exactly the fields it always did,
    // and a lockfile written before them reads with none.
    let mut old = Lockfile::new();
    old.upsert("fugue.test.tones", entry(Default::default()));
    let written: serde_json::Value = serde_json::from_slice(&old.to_bytes().unwrap()).unwrap();
    let fields: Vec<_> = written["packages"]["fugue.test.tones"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(fields, ["integrity", "kind", "path", "source", "version"]);
    let reread = Lockfile::from_slice(&old.to_bytes().unwrap()).unwrap();
    assert!(reread.packages["fugue.test.tones"].files.is_empty());
}
