//! Reading, hashing and verifying lockfiles and the packages they lock.

use super::{LockError, LockedPackage, Lockfile, LOCKFILE_NAME};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

impl Lockfile {
    /// Read and parse (and upgrade) a lockfile from disk.
    pub fn read(path: &Path) -> Result<Self, Box<dyn Error>> {
        Self::from_slice(&fs::read(path)?)
    }

    /// Read and upgrade the lockfile at `path`, or start a fresh empty one
    /// if it does not exist.
    pub fn read_or_new(path: &Path) -> Result<Self, Box<dyn Error>> {
        if path.exists() {
            Self::read(path)
        } else {
            Ok(Self::new())
        }
    }

    /// Read `path` (or start fresh), merge in `entries`/`roots`, and return
    /// the serialized v2 bytes — the update `fyug install` writes.
    pub fn merged_bytes(
        path: &Path,
        entries: Vec<(String, LockedPackage)>,
        roots: &[String],
    ) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut lockfile = Self::read_or_new(path)?;
        lockfile.merge(entries, roots);
        lockfile.to_bytes()
    }

    /// Verify the first existing lockfile among `candidates` against
    /// `packages_dir`. A missing lockfile is not an error — a frozen load
    /// only enforces a lockfile that is actually present. Callers supply the
    /// candidate paths per their own host conventions.
    pub fn verify_first(candidates: &[PathBuf], packages_dir: &Path) -> Result<(), Box<dyn Error>> {
        for path in candidates {
            if path.is_file() {
                return Self::read(path)?.verify(packages_dir).map_err(Into::into);
            }
        }
        Ok(())
    }

    /// Look for a `fugue.lock.json` next to an invention file.
    pub fn find_beside(invention_path: &Path) -> Option<PathBuf> {
        let candidate = invention_path.parent()?.join(LOCKFILE_NAME);
        candidate.is_file().then_some(candidate)
    }

    /// Verify every locked package is present under `packages_dir` and its
    /// contents still hash to the recorded integrity. The version is found by
    /// id and version under `packages_dir` (installed, or a source
    /// checkout), never the recorded path, so the lockfile is portable
    /// across machines. Frozen loads verify only the packages an
    /// invention uses (see [`Lockfile::verify_packages`]); this checks all.
    pub fn verify(&self, packages_dir: &Path) -> Result<(), LockError> {
        self.verify_ids(packages_dir, self.packages.keys().map(String::as_str))
    }

    /// Verify the locked packages named by `ids` (ids the lockfile does
    /// not lock are skipped), aggregating every problem into one error.
    pub(super) fn verify_ids<'a>(
        &self,
        packages_dir: &Path,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), LockError> {
        let problems: Vec<String> = ids
            .into_iter()
            .filter_map(|id| {
                let package = self.packages.get(id)?;
                verify_package(id, package, packages_dir)
            })
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(LockError { problems })
        }
    }
}

/// One locked package's problem, if any: not installed at its canonical
/// location, missing its integrity hash, or hashing to something else.
pub(super) fn verify_package(
    id: &str,
    package: &LockedPackage,
    packages_dir: &Path,
) -> Option<String> {
    let dir = match locked_dir(id, package, packages_dir) {
        Ok(dir) => dir,
        Err(problem) => return Some(problem),
    };
    let actual = compute_integrity(&dir);
    integrity_problem(id, package, actual.map_err(|err| err.to_string())).err()
}

/// Verifies one locked package as [`verify_package`] does, and returns
/// its directory and the SHA-256 of each file the integrity hashed (keyed
/// by normalized relative path), so the bytes a later load consumes can
/// be checked against the ones verified here.
pub(super) fn verify_package_files(
    id: &str,
    package: &LockedPackage,
    packages_dir: &Path,
) -> Result<(PathBuf, BTreeMap<String, String>), String> {
    let dir = locked_dir(id, package, packages_dir)?;
    let mut files = BTreeMap::new();
    let actual = hash_dir(&dir, Some(&mut files)).map_err(|err| err.to_string());
    integrity_problem(id, package, actual)?;
    Ok((dir, files))
}

/// Where the locked version of `id` is under `packages_dir`, in either
/// layout (see `crate::pkg::layout`): the exact locked version must be
/// present, and it must have an integrity hash to check.
fn locked_dir(id: &str, package: &LockedPackage, packages_dir: &Path) -> Result<PathBuf, String> {
    let dir = match crate::pkg::layout::version_dir(packages_dir, id, &package.version) {
        Ok(Some(dir)) => dir,
        Ok(None) => {
            let found = match crate::pkg::layout::available(packages_dir, id) {
                Ok(crate::pkg::layout::Available::Source(version)) => {
                    format!("; the source checkout there is version {version}")
                }
                _ => String::new(),
            };
            return Err(format!(
                "{id}@{} is not installed (expected {}){found}",
                package.version,
                packages_dir.join(id).join(&package.version).display()
            ));
        }
        Err(err) => return Err(format!("{id}@{}: {err}", package.version)),
    };
    if package.integrity.is_empty() {
        return Err(format!(
            "{id}@{} has no integrity hash; run `fyug install` to refresh the lockfile",
            package.version
        ));
    }
    Ok(dir)
}

fn integrity_problem(
    id: &str,
    package: &LockedPackage,
    actual: Result<String, String>,
) -> Result<(), String> {
    match actual {
        Ok(actual) if actual == package.integrity => Ok(()),
        Ok(actual) => Err(format!(
            "{id}@{} integrity mismatch (expected {}, got {actual})",
            package.version, package.integrity
        )),
        Err(err) => Err(format!(
            "{id}@{}: failed to hash installed contents: {err}",
            package.version
        )),
    }
}

/// Compute `sha256:<hex>` over a directory's contents.
///
/// Files are visited in sorted relative-path order; each contributes its
/// normalized relative path and raw bytes (both length-prefixed) to the
/// digest, so the result is stable across platforms and filesystem walk
/// order. `.git` is skipped; symlinks are ignored (installs never copy
/// them).
pub fn compute_integrity(dir: &Path) -> Result<String, Box<dyn Error>> {
    hash_dir(dir, None)
}

/// [`compute_integrity`] and each file's own `sha256:<hex>`, by the
/// normalized relative path the integrity hashed it under, from one
/// read: what a lock entry's `files` records.
pub fn compute_file_hashes(
    dir: &Path,
) -> Result<(String, BTreeMap<String, String>), Box<dyn Error>> {
    let mut files = BTreeMap::new();
    let integrity = hash_dir(dir, Some(&mut files))?;
    let files = files
        .into_iter()
        .map(|(path, hex)| (path, format!("sha256:{hex}")))
        .collect();
    Ok((integrity, files))
}

/// [`compute_integrity`], also recording each file's own SHA-256 in
/// `files` when given, from the same read.
fn hash_dir(
    dir: &Path,
    mut files: Option<&mut BTreeMap<String, String>>,
) -> Result<String, Box<dyn Error>> {
    let mut hasher = Sha256::new();
    for rel in &integrity_files(dir)? {
        hasher.update((rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        // Streamed under the same per-file cap discovery applies to local
        // audio assets, so a file is accepted on both paths or neither.
        let file = crate::pkg::read_limit::HashedFile::open(&dir.join(rel))?;
        hasher.update(file.size().to_le_bytes());
        let mut own = files.is_some().then(Sha256::new);
        file.stream(|chunk| {
            hasher.update(chunk);
            if let Some(own) = own.as_mut() {
                own.update(chunk);
            }
        })?;
        if let (Some(files), Some(own)) = (files.as_deref_mut(), own) {
            files.insert(rel.clone(), crate::hex::lower_hex(&own.finalize()));
        }
    }
    Ok(format!(
        "sha256:{}",
        crate::hex::lower_hex(&hasher.finalize())
    ))
}

/// The sorted, normalized relative paths [`compute_integrity`] hashes, so
/// a cache can key a package's integrity on exactly the same file set.
pub fn integrity_files(dir: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files.sort();
    Ok(files)
}

/// Collect normalized (`/`-separated) relative file paths under `root`.
fn collect_files(root: &Path, current: &Path, out: &mut Vec<String>) -> Result<(), Box<dyn Error>> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if entry.file_name() == ".git" {
                continue;
            }
            collect_files(root, &entry.path(), out)?;
        } else if file_type.is_file() {
            let rel = entry.path().strip_prefix(root)?.to_owned();
            let normalized = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push(normalized);
        }
    }
    Ok(())
}
