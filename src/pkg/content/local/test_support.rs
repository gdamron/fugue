//! Folders and files the content tests read.

use super::*;

/// Empty packages and workspace folders, both still to be made.
pub(super) fn roots() -> (tempfile::TempDir, ContentRoots) {
    let temp = tempfile::tempdir().unwrap();
    let roots = ContentRoots {
        packages: temp.path().join("packs"),
        workspace: temp.path().join("inventions"),
    };
    (temp, roots)
}

/// Writes `bytes` to `path`, making its folder.
pub(super) fn write_bytes(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Writes `value` to `path` as JSON, making its folder.
pub(super) fn write_json(path: &Path, value: &serde_json::Value) {
    write_bytes(path, &serde_json::to_vec(value).unwrap());
}
