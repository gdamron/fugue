//! Replacing a file all at once: its new contents are written and synced
//! beside it, then renamed over it, so a reader never sees half of them and
//! a write that fails leaves the file as it was.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A file's new contents, written and synced beside it in its own directory
/// with its permissions, waiting to be renamed over it. Dropped without
/// being placed, the staged file is removed.
pub(crate) struct StagedFile {
    path: PathBuf,
    beside: PathBuf,
    placed: bool,
}

impl StagedFile {
    /// Stages `contents` for the file at `path`, which need not exist yet.
    pub(crate) fn new(path: &Path, contents: &[u8]) -> std::io::Result<Self> {
        let permissions = match fs::metadata(path) {
            Ok(metadata) => Some(metadata.permissions()),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let beside = beside(path);
        // Made here or not at all, so the file removed on drop is this
        // one's own.
        let mut file = (fs::OpenOptions::new().write(true).create_new(true)).open(&beside)?;
        let staged = Self {
            path: path.to_owned(),
            beside,
            placed: false,
        };
        file.write_all(contents)?;
        file.sync_all()?;
        if let Some(permissions) = permissions {
            fs::set_permissions(&staged.beside, permissions)?;
        }
        Ok(staged)
    }

    /// The file it is staged for.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Renames the staged contents over the file, in one rename.
    pub(crate) fn place(mut self) -> std::io::Result<()> {
        fs::rename(&self.beside, &self.path)?;
        self.placed = true;
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.placed {
            let _ = fs::remove_file(&self.beside);
        }
    }
}

/// A hidden file name beside `path`, unique to this replacement: the
/// process and a count, so replacements of one file never share one.
fn beside(path: &Path) -> PathBuf {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(
        ".{name}.{}.{}.staged",
        std::process::id(),
        MADE.fetch_add(1, Ordering::Relaxed)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = (fs::read_dir(dir).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_is_made_or_replaced_only_once_placed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("piece.json");
        for contents in ["first", "second"] {
            let before = fs::read_to_string(&path).ok();
            let staged = StagedFile::new(&path, contents.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&path).ok(), before);
            staged.place().unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), contents);
            assert_eq!(names(dir.path()), ["piece.json"]);
        }
    }

    #[test]
    fn a_file_staged_and_dropped_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("piece.json");
        drop(StagedFile::new(&path, b"new").unwrap());
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn two_files_staged_for_one_path_do_not_share_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("piece.json");
        let first = StagedFile::new(&path, b"first").unwrap();
        let second = StagedFile::new(&path, b"second").unwrap();
        second.place().unwrap();
        first.place().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");
        assert_eq!(names(dir.path()), ["piece.json"]);
    }
}
