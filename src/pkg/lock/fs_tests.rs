use super::*;
use std::fs;

fn write_pkg(root: &std::path::Path, id: &str, version: &str, body: &str) -> std::path::PathBuf {
    let dir = root.join(id).join(version);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("fugue.pkg.json"), body).unwrap();
    dir
}

#[test]
fn integrity_is_stable_and_content_sensitive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_pkg(tmp.path(), "fugue.demo.x", "1.0.0", "alpha");
    let first = compute_integrity(&dir).unwrap();
    let second = compute_integrity(&dir).unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with("sha256:"));

    fs::write(dir.join("fugue.pkg.json"), "beta").unwrap();
    assert_ne!(first, compute_integrity(&dir).unwrap());
}

#[test]
fn verify_passes_then_fails_after_tamper() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_pkg(tmp.path(), "fugue.demo.x", "1.0.0", "alpha");
    let integrity = compute_integrity(&dir).unwrap();

    let mut lock = Lockfile::new();
    lock.upsert(
        "fugue.demo.x",
        LockedPackage {
            files: Default::default(),
            version: "1.0.0".into(),
            kind: "module".into(),
            source: LockSource::Local {
                path: dir.display().to_string(),
            },
            integrity,
            path: dir.clone(),
            dependencies: Vec::new(),
        },
    );
    assert!(lock.verify(tmp.path()).is_ok());

    fs::write(dir.join("fugue.pkg.json"), "tampered").unwrap();
    let err = lock.verify(tmp.path()).unwrap_err();
    assert_eq!(err.problems.len(), 1);
    assert!(err.problems[0].contains("fugue.demo.x"));
    assert!(err.problems[0].contains("integrity mismatch"));
}

#[test]
fn merged_bytes_creates_and_preserves_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(LOCKFILE_NAME);
    let entry = |version: &str| LockedPackage {
        files: Default::default(),
        version: version.to_string(),
        kind: "development".into(),
        source: LockSource::Local {
            path: "/pkg".into(),
        },
        integrity: "sha256:abc".into(),
        path: PathBuf::from("/packs"),
        dependencies: Vec::new(),
    };

    let first = Lockfile::merged_bytes(
        &path,
        vec![("fugue.demo.a".into(), entry("1.0.0"))],
        &["fugue.demo.a".into()],
    )
    .unwrap();
    fs::write(&path, first).unwrap();

    let second = Lockfile::merged_bytes(
        &path,
        vec![("fugue.demo.b".into(), entry("2.0.0"))],
        &["fugue.demo.b".into()],
    )
    .unwrap();
    let lock = Lockfile::from_slice(&second).unwrap();
    assert_eq!(lock.version, LOCKFILE_VERSION);
    assert_eq!(lock.packages.len(), 2);
    assert_eq!(lock.roots.len(), 2);
}

#[test]
fn verify_first_uses_first_existing_candidate() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_pkg(tmp.path(), "fugue.demo.x", "1.0.0", "alpha");
    let integrity = compute_integrity(&dir).unwrap();
    let mut lock = Lockfile::new();
    lock.upsert(
        "fugue.demo.x",
        LockedPackage {
            files: Default::default(),
            version: "1.0.0".into(),
            kind: "module".into(),
            source: LockSource::Local {
                path: dir.display().to_string(),
            },
            integrity,
            path: dir.clone(),
            dependencies: Vec::new(),
        },
    );
    let lock_path = tmp.path().join(LOCKFILE_NAME);
    fs::write(&lock_path, lock.to_bytes().unwrap()).unwrap();

    let missing = tmp.path().join("nope").join(LOCKFILE_NAME);
    // First candidate is absent, second exists and validates.
    assert!(Lockfile::verify_first(&[missing.clone(), lock_path], tmp.path()).is_ok());
    // No candidate present → nothing to enforce.
    assert!(Lockfile::verify_first(&[missing], tmp.path()).is_ok());
}

#[test]
fn verify_reports_missing_install() {
    let tmp = tempfile::tempdir().unwrap();
    let mut lock = Lockfile::new();
    lock.upsert(
        "fugue.demo.missing",
        LockedPackage {
            files: Default::default(),
            version: "2.0.0".into(),
            kind: "module".into(),
            source: LockSource::Local {
                path: String::new(),
            },
            integrity: "sha256:deadbeef".into(),
            path: PathBuf::new(),
            dependencies: Vec::new(),
        },
    );
    let err = lock.verify(tmp.path()).unwrap_err();
    assert!(err.problems[0].contains("is not installed"));
}
