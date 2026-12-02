//! Hash-pinned sample packs: a `samples.json` that gives every file's SHA-256
//! and size, so a pack fetched file by file from a package CDN is checked
//! before anything of it is used or kept.
//!
//! [`check`] decides, from the entry alone and before any audio is fetched,
//! whether a pack may be fetched this way: every file pinned, every path a
//! plain relative path that cannot leave the package or collide with another
//! on a case-insensitive filesystem, and the whole within the size a package
//! CDN serves. [`check_bytes`] then checks each fetched file.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[cfg(not(target_arch = "wasm32"))]
use super::SampleFile;
use super::SamplePackManifest;

/// The most files a pinned pack may list.
pub const MAX_FILES: usize = 10_000;
/// The most bytes a pinned pack's files may hold together: 150 MB, the
/// largest npm package jsDelivr serves.
pub const MAX_PACKAGE_BYTES: u64 = 150_000_000;
/// The longest path segment, in bytes, that every filesystem accepts.
const MAX_SEGMENT_BYTES: usize = 255;
/// Files every package holds beside its samples, which no sample may be.
const RESERVED: [&str; 2] = ["fugue.pkg.json", "package.json"];

/// Why a pack cannot be fetched by hash, or why a fetched file is not the one
/// its pack lists. Each names the file it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinError {
    /// A file without a `sha256` or a `size`.
    Unpinned { path: String },
    /// A path a fetch may not write: not plain ASCII letters, digits, `.`,
    /// `_` and `-` in `/`-separated segments, a segment starting or ending
    /// with `.`, a Windows device name, or one too long.
    UnsafePath { path: String },
    /// A path that is, sits under, or is a folder of one of the package's
    /// own files (`fugue.pkg.json`, `package.json` or its entry).
    ReservedPath { path: String },
    /// Two paths that are the same file on a case-insensitive filesystem, a
    /// file that is also another file's folder, or one folder spelled two
    /// ways.
    Collision { path: String, other: String },
    /// More files than [`MAX_FILES`].
    TooManyFiles { count: usize },
    /// Files that together hold more than [`MAX_PACKAGE_BYTES`].
    TooLarge { bytes: u64 },
    /// A fetched file whose length is not the listed size.
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    /// A fetched file whose SHA-256 is not the listed one.
    HashMismatch {
        path: String,
        expected: String,
        actual: String,
    },
}

impl fmt::Display for PinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PinError::Unpinned { path } => write!(
                f,
                "`{path}` has no sha256 and size in the pack's index, so it cannot be checked"
            ),
            PinError::UnsafePath { path } => write!(
                f,
                "`{path}` is not a path a package may hold: use letters, digits, `.`, `_` and `-` \
                 in `/`-separated segments that do not start or end with `.` and are not a Windows \
                 device name such as `con` or `nul`"
            ),
            PinError::ReservedPath { path } => {
                write!(
                    f,
                    "`{path}` clashes with one of the package's own files \
                     (`fugue.pkg.json`, `package.json` or its entry)"
                )
            }
            PinError::Collision { path, other } => write!(
                f,
                "`{path}` and `{other}` would be the same path on a case-insensitive filesystem"
            ),
            PinError::TooManyFiles { count } => write!(
                f,
                "the pack lists {count} files; a fetched pack lists at most {MAX_FILES}"
            ),
            PinError::TooLarge { bytes } => write!(
                f,
                "the pack's files hold {bytes} bytes; a fetched pack holds at most \
                 {MAX_PACKAGE_BYTES}"
            ),
            PinError::SizeMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "`{path}` is {actual} bytes, but the pack's index lists {expected}"
            ),
            PinError::HashMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "`{path}` has SHA-256 {actual}, but the pack's index lists {expected}"
            ),
        }
    }
}

impl std::error::Error for PinError {}

/// Whether `manifest` is hash-pinned: every file gives its SHA-256 and size.
pub fn pinned(manifest: &SamplePackManifest) -> bool {
    manifest
        .files
        .iter()
        .all(|file| file.sha256.is_some() && file.size.is_some())
}

/// Checks that the pack whose entry is `manifest`, read from `entry_path`
/// (its `samples.json`), may be fetched by hash: see the module docs. Run it
/// on a validated entry before fetching any listed file.
pub fn check(manifest: &SamplePackManifest, entry_path: &str) -> Result<(), PinError> {
    if manifest.files.len() > MAX_FILES {
        return Err(PinError::TooManyFiles {
            count: manifest.files.len(),
        });
    }
    let entry_lower = entry_path.to_ascii_lowercase();
    // The package's own files are in the namespace too: a sample may not be
    // one of them, nor sit under one, nor be one of the entry's folders.
    let mut folded: BTreeSet<String> = RESERVED.iter().map(|name| name.to_string()).collect();
    folded.insert(entry_lower.clone());
    let mut total: u64 = 0;
    for file in &manifest.files {
        let path = file.path.as_str();
        let (Some(_), Some(size)) = (&file.sha256, file.size) else {
            return Err(PinError::Unpinned { path: path.into() });
        };
        if !is_safe_path(path) {
            return Err(PinError::UnsafePath { path: path.into() });
        }
        let lower = path.to_ascii_lowercase();
        if RESERVED.contains(&lower.as_str()) || lower == entry_lower {
            return Err(PinError::ReservedPath { path: path.into() });
        }
        if !folded.insert(lower) {
            return Err(collision(manifest, path, &entry_lower));
        }
        total = total.saturating_add(size);
    }
    // A file may not also be the folder of another, and a folder is spelled
    // one way: a case-insensitive filesystem would merge `samples/` and
    // `Samples/`, so the same files would hash differently there.
    let mut folders: BTreeMap<String, &str> = BTreeMap::new();
    let paths =
        std::iter::once(entry_path).chain(manifest.files.iter().map(|file| file.path.as_str()));
    for path in paths {
        let mut parent = path;
        while let Some((folder, _)) = parent.rsplit_once('/') {
            let lower = folder.to_ascii_lowercase();
            if folded.contains(&lower) {
                return Err(collision(manifest, folder, &entry_lower));
            }
            match folders.get(&lower) {
                Some(spelled) if *spelled != folder => {
                    return Err(PinError::Collision {
                        path: (*spelled).into(),
                        other: folder.into(),
                    });
                }
                Some(_) => {}
                None => {
                    folders.insert(lower, folder);
                }
            }
            parent = folder;
        }
    }
    if total > MAX_PACKAGE_BYTES {
        return Err(PinError::TooLarge { bytes: total });
    }
    Ok(())
}

/// The two listed paths that fold to `path`'s lowercase form, or that are
/// `path` and a file inside it; or, when `path` is one of the package's own
/// files or a folder of its entry (`entry_lower`), the listed path that
/// clashes with it.
fn collision(manifest: &SamplePackManifest, path: &str, entry_lower: &str) -> PinError {
    let lower = path.to_ascii_lowercase();
    let own = RESERVED.contains(&lower.as_str())
        || lower == entry_lower
        || entry_lower.starts_with(&format!("{lower}/"));
    let mut clashing = manifest
        .files
        .iter()
        .map(|file| file.path.as_str())
        .filter(|other| {
            let other = other.to_ascii_lowercase();
            other == lower || other.starts_with(&format!("{lower}/"))
        });
    let first = clashing.next().unwrap_or(path).to_string();
    if own {
        return PinError::ReservedPath { path: first };
    }
    let other = clashing.next().unwrap_or(path).to_string();
    PinError::Collision { path: first, other }
}

/// Whether `path` is a plain relative path a fetch may write anywhere:
/// `/`-separated segments of ASCII letters, digits, `.`, `_` and `-`, none
/// empty, none starting or ending with `.`, none a Windows device name, none
/// longer than 255 bytes.
pub fn is_safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment.len() <= MAX_SEGMENT_BYTES
                && !segment.starts_with('.')
                // Windows drops a trailing period, so `a.wav.` is `a.wav` there.
                && !segment.ends_with('.')
                && !is_device_name(segment)
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// Whether Windows reads `segment` as a device rather than a file: `con`,
/// `prn`, `aux`, `nul`, `com0`-`com9` or `lpt0`-`lpt9`, in any case, with
/// or without an extension (`nul.wav` is the device too).
fn is_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let stem = stem.to_ascii_lowercase();
    match stem.as_bytes() {
        [a, b, c] => matches!(&[*a, *b, *c], b"con" | b"prn" | b"aux" | b"nul"),
        [a, b, c, digit] => matches!(&[*a, *b, *c], b"com" | b"lpt") && digit.is_ascii_digit(),
        _ => false,
    }
}

/// Whether `hash` is a SHA-256 as an index writes it: 64 lowercase hex
/// digits.
pub fn is_sha256_hex(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Checks fetched `bytes` against `file`'s listed size and SHA-256. A file
/// [`check`] passed is always pinned; an unpinned one is refused.
#[cfg(not(target_arch = "wasm32"))]
pub fn check_bytes(file: &SampleFile, bytes: &[u8]) -> Result<(), PinError> {
    use sha2::{Digest, Sha256};
    let (Some(expected), Some(size)) = (&file.sha256, file.size) else {
        return Err(PinError::Unpinned {
            path: file.path.clone(),
        });
    };
    let actual = bytes.len() as u64;
    if actual != size {
        return Err(PinError::SizeMismatch {
            path: file.path.clone(),
            expected: size,
            actual,
        });
    }
    let actual = crate::hex::lower_hex(&Sha256::digest(bytes));
    if &actual != expected {
        return Err(PinError::HashMismatch {
            path: file.path.clone(),
            expected: expected.clone(),
            actual,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
