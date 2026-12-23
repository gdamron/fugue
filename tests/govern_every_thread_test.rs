//! The lock a host governs a session with holds on every thread of the
//! process, a script's included. It is the only test in this file: the lock
//! is the process's.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use fugue::pkg::lock::{govern, FrozenLock};
use fugue::{resolve_package_asset, LockSource, LockedPackage, Lockfile, PackageAudioRef};

const KIT: &str = "fugue.test.kit";

/// Installs the kit at `version` under `packs`, and returns its lock entry.
fn install(packs: &Path, version: &str) -> LockedPackage {
    let dir = packs.join(KIT).join(version);
    fs::create_dir_all(&dir).unwrap();
    let manifest = serde_json::json!({"id": KIT, "version": version, "kind": "sample-pack",
        "license": "CC0-1.0", "authors": [{"name": "Test"}], "targets": ["external-agent"],
        "entry": {"samples": "samples.json"}});
    fs::write(dir.join("fugue.pkg.json"), manifest.to_string()).unwrap();
    fs::write(dir.join("a.wav"), version).unwrap();
    LockedPackage {
        version: version.into(),
        kind: "sample-pack".into(),
        source: LockSource::Registry {
            id: KIT.into(),
            version: version.into(),
        },
        integrity: fugue::compute_integrity(&dir).unwrap(),
        path: dir,
        dependencies: Vec::new(),
        files: Default::default(),
    }
}

/// The version of the kit a thread of its own resolves.
fn resolved_on_another_thread(packs: &Path) -> String {
    let packs = packs.to_path_buf();
    let resolve = move || {
        let reference = PackageAudioRef::parse(&format!("{KIT}@^1.0.0:a.wav")).unwrap();
        let resolved = resolve_package_asset(&reference, &packs, None).unwrap();
        resolved.version.to_string()
    };
    std::thread::spawn(resolve).join().unwrap()
}

#[test]
fn a_sessions_lock_governs_its_other_threads() {
    let temp = tempfile::tempdir().unwrap();
    let packs = temp.path().join("packs");
    let mut lockfile = Lockfile::new();
    lockfile.upsert(KIT, install(&packs, "1.0.0"));
    install(&packs, "1.1.0");
    let path = temp.path().join(fugue::LOCKFILE_NAME);
    fs::write(&path, lockfile.to_bytes().unwrap()).unwrap();

    assert_eq!(resolved_on_another_thread(&packs), "1.1.0");
    let lock = FrozenLock::find(&[path], &packs).unwrap().unwrap();
    govern(Some(Arc::new(lock)));
    assert_eq!(resolved_on_another_thread(&packs), "1.0.0");
    govern(None);
    assert_eq!(resolved_on_another_thread(&packs), "1.1.0");
}
