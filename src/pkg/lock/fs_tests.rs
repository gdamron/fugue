use super::*;
use std::fs;
use std::path::{Path, PathBuf};

const ID: &str = "fugue.demo.x";

/// `id@version` installed under `packs`, holding `body` as its one file.
fn install(packs: &Path, id: &str, version: &str, body: &str) -> PathBuf {
    let dir = packs.join(id).join(version);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("fugue.pkg.json"), body).unwrap();
    dir
}

fn entry(version: &str, integrity: &str) -> LockedPackage {
    LockedPackage {
        files: Default::default(),
        version: version.into(),
        kind: "module".into(),
        source: LockSource::Local {
            path: String::new(),
        },
        integrity: integrity.into(),
        path: PathBuf::new(),
        dependencies: Vec::new(),
    }
}

/// A lockfile locking [`ID`] at 1.0.0 with `integrity`.
fn locking(integrity: &str) -> Lockfile {
    let mut lock = Lockfile::new();
    lock.upsert(ID, entry("1.0.0", integrity));
    lock
}

#[test]
fn integrity_is_stable_and_content_sensitive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = install(tmp.path(), ID, "1.0.0", "alpha");
    let first = compute_integrity(&dir).unwrap();
    assert_eq!(first, compute_integrity(&dir).unwrap());
    assert!(first.starts_with("sha256:"));

    fs::write(dir.join("fugue.pkg.json"), "beta").unwrap();
    assert_ne!(first, compute_integrity(&dir).unwrap());
}

#[test]
fn integrity_leaves_out_git_and_symlinks_and_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = install(tmp.path(), ID, "1.0.0", "alpha");
    let before = compute_integrity(&dir).unwrap();
    fs::create_dir_all(dir.join("sub/.git")).unwrap();
    fs::write(dir.join("sub/.git/HEAD"), "ref").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("fugue.pkg.json"), dir.join("link.json")).unwrap();
    assert_eq!(compute_integrity(&dir).unwrap(), before);

    fs::write(dir.join("sub/.hidden"), "heard").unwrap();
    assert_ne!(compute_integrity(&dir).unwrap(), before);
}

#[test]
fn file_hashes_name_each_file_the_integrity_covers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = install(tmp.path(), ID, "1.0.0", "alpha");
    fs::create_dir_all(dir.join("kick")).unwrap();
    fs::write(dir.join("kick/long.wav"), "").unwrap();
    let (integrity, files) = compute_file_hashes(&dir).unwrap();
    assert_eq!(integrity, compute_integrity(&dir).unwrap());
    // The published SHA-256 of "alpha" and of nothing.
    let expected = [
        (
            "fugue.pkg.json",
            "sha256:8ed3f6ad685b959ead7022518e1af76cd816f8e8ec7ccdda1ed4018e8f2223f8",
        ),
        (
            "kick/long.wav",
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
    ];
    let files: Vec<_> = (files.iter())
        .map(|(path, hash)| (path.as_str(), hash.as_str()))
        .collect();
    assert_eq!(files, expected);
}

#[test]
fn verify_passes_then_fails_after_tamper() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = install(tmp.path(), ID, "1.0.0", "alpha");
    let lock = locking(&compute_integrity(&dir).unwrap());
    assert!(lock.verify(tmp.path()).is_ok());

    fs::write(dir.join("fugue.pkg.json"), "tampered").unwrap();
    let err = lock.verify(tmp.path()).unwrap_err();
    assert_eq!(err.problems.len(), 1);
    assert!(err.problems[0].contains(ID));
    assert!(err.problems[0].contains("integrity mismatch"));
}

#[test]
fn verify_refuses_an_entry_with_no_integrity() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), ID, "1.0.0", "alpha");
    let v1 = br#"{"version": 1, "packages": {"fugue.demo.x": {"version": "1.0.0"}}}"#;
    let err = (Lockfile::from_slice(v1).unwrap().verify(tmp.path())).unwrap_err();
    assert!(err.problems[0].contains("has no integrity hash"), "{err}");
}

#[test]
fn verify_reports_missing_install() {
    let tmp = tempfile::tempdir().unwrap();
    let err = locking("sha256:deadbeef").verify(tmp.path()).unwrap_err();
    assert!(err.problems[0].contains("is not installed"));
}

#[test]
fn merged_bytes_creates_and_preserves_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(LOCKFILE_NAME);
    let merge = |id: &str, version: &str| {
        let entries = vec![(id.to_string(), entry(version, "sha256:abc"))];
        Lockfile::merged_bytes(&path, entries, &[id.to_string()]).unwrap()
    };
    fs::write(&path, merge("fugue.demo.b", "1.0.0")).unwrap();
    let lock = Lockfile::from_slice(&merge("fugue.demo.a", "2.0.0")).unwrap();
    assert_eq!(lock.packages["fugue.demo.b"].version, "1.0.0");
    assert_eq!(lock.packages["fugue.demo.a"].version, "2.0.0");
    assert_eq!(lock.roots, ["fugue.demo.a", "fugue.demo.b"]);
}

#[test]
fn verify_first_enforces_the_first_lockfile_that_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = install(tmp.path(), ID, "1.0.0", "alpha");
    let written = |name: &str, integrity: &str| {
        let path = tmp.path().join(name);
        fs::write(&path, locking(integrity).to_bytes().unwrap()).unwrap();
        path
    };
    let good = written("good.json", &compute_integrity(&dir).unwrap());
    let bad = written("bad.json", "sha256:other");
    let missing = tmp.path().join("missing.json");
    let verify = |candidates: &[&PathBuf]| {
        let candidates: Vec<_> = candidates.iter().map(|path| path.to_path_buf()).collect();
        Lockfile::verify_first(&candidates, tmp.path())
    };
    assert!(verify(&[&missing, &good, &bad]).is_ok());
    let err = verify(&[&missing, &bad, &good]).unwrap_err().to_string();
    assert!(err.contains("integrity mismatch"), "{err}");
    // With none present there is nothing to enforce.
    assert!(verify(&[&missing]).is_ok());
}
