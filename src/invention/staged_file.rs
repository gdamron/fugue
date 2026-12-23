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
        let (beside, mut file) = make_beside(path)?;
        let staged = Self {
            path: path.to_owned(),
            beside,
            placed: false,
        };
        file.write_all(contents)?;
        // A network drive may not sync at all: the contents are written, so
        // the save goes on without it.
        unless_unsupported(file.sync_all())?;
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

/// `result`, a refusal that the file system cannot do it counted as done.
fn unless_unsupported(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if is_unsupported(&error) => Ok(()),
        result => result,
    }
}

/// Whether `error` says the file system does not support the call.
fn is_unsupported(error: &std::io::Error) -> bool {
    // `ErrorKind` leaves out the code file systems answer with on macOS.
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(code) if code == libc::ENOTSUP || code == libc::EOPNOTSUPP)
    {
        return true;
    }
    error.kind() == ErrorKind::Unsupported
}

/// Makes a file beside `path`, under a name nothing has yet, so the file
/// removed on drop is this one's own. A name can be taken by what a process
/// killed while writing left, where process numbers repeat (in a container).
fn make_beside(path: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    loop {
        let beside = beside(path);
        match (fs::OpenOptions::new().write(true).create_new(true)).open(&beside) {
            Ok(file) => return Ok((beside, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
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
    fn a_name_left_by_another_process_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("piece.json");
        // The names next in line, whichever of them other tests take.
        let next = StagedFile::new(&path, b"").unwrap().beside.clone();
        let name = next.file_name().unwrap().to_str().unwrap().to_string();
        let parts: Vec<&str> = name.rsplitn(3, '.').collect();
        let count: u64 = parts[1].parse().unwrap();
        for later in count + 1..count + 50 {
            fs::write(
                dir.path().join(format!("{}.{later}.staged", parts[2])),
                "left",
            )
            .unwrap();
        }

        let staged = StagedFile::new(&path, b"new").unwrap();
        staged.place().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(names(dir.path()).len(), 50, "what was left stays");
    }

    #[cfg(unix)]
    #[test]
    fn only_a_call_the_file_system_lacks_is_passed_over() {
        let failed = |code| unless_unsupported(Err(std::io::Error::from_raw_os_error(code)));
        for code in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS] {
            assert!(failed(code).is_ok(), "{code}");
        }
        for code in [libc::EIO, libc::ENOSPC, libc::EDQUOT] {
            assert!(failed(code).is_err(), "{code}");
        }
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
