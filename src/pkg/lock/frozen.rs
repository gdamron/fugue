//! The lockfile that governs a frozen session, enforced where package refs
//! resolve.
//!
//! While a [`FrozenLock`] governs (see [`super::govern`]), every load path
//! resolves a package it locks to exactly the locked version, after that
//! version's bytes have been verified against the lock's integrity. A ref
//! the locked version does not satisfy, a locked version that is not present
//! and bytes that hash to something else are refused. A package the lockfile
//! does not lock is not governed.
//!
//! Verification is bound to the bytes a load consumes, not only to the
//! package id. Any file under the dir of a locked package is governed,
//! however its path is spelled: it must be one of the locked version's
//! verified files, with those bytes, wherever a load reads it (see
//! [`super::check_bytes`]). A file the integrity skips (a symlink, anything
//! under `.git`), one edited since, and one of another version of the
//! package are refused.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use semver::{Version, VersionReq};

use super::{LockError, Lockfile};
use crate::pkg::content::ContentRoots;
use crate::Invention;

/// A governing lockfile: read once when a frozen session loads, and the
/// locked packages whose bytes have been verified against it since.
#[derive(Debug)]
pub struct FrozenLock {
    path: PathBuf,
    lockfile: Lockfile,
    packages_dir: PathBuf,
    /// `packages_dir` with every link resolved, once it exists.
    canonical_packages: OnceLock<PathBuf>,
    /// Each locked package verified so far, by id.
    verified: Mutex<BTreeMap<String, Arc<Verified>>>,
}

/// A locked package whose bytes hashed to the lock's integrity: its
/// directory relative to the packages dir, and the SHA-256 of each file that
/// hash covered, by normalized relative path.
#[derive(Debug)]
struct Verified {
    within: PathBuf,
    files: BTreeMap<String, String>,
}

impl FrozenLock {
    /// The first existing lockfile among `candidates`, governing packages
    /// under `packages_dir`. `None` when there is none: a frozen load only
    /// enforces a lockfile that is present.
    pub fn find(
        candidates: &[PathBuf],
        packages_dir: &Path,
    ) -> Result<Option<Self>, Box<dyn Error>> {
        let Some(path) = candidates.iter().find(|path| path.is_file()) else {
            return Ok(None);
        };
        Ok(Some(Self {
            lockfile: Lockfile::read(path)?,
            path: path.clone(),
            packages_dir: packages_dir.to_path_buf(),
            canonical_packages: OnceLock::new(),
            verified: Mutex::default(),
        }))
    }

    /// The lockfile's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Verifies up front the packages `invention` uses and their locked
    /// dependencies (every locked package when that set cannot be known),
    /// so a tampered package fails the load before anything builds. Those
    /// packages are then not hashed again when they resolve.
    pub fn verify_invention(&self, invention: &Invention) -> Result<(), Box<dyn Error>> {
        let used = ContentRoots::from_environment().ok().and_then(|roots| {
            ContentRoots {
                packages: self.packages_dir.clone(),
                ..roots
            }
            .used_packages(invention)
        });
        let ids = match used {
            Some(used) => self
                .lockfile
                .dependency_closure(used.iter().map(String::as_str)),
            None => self.lockfile.packages.keys().cloned().collect(),
        };
        let problems: Vec<String> = ids
            .iter()
            .filter(|id| self.lockfile.packages.contains_key(*id))
            .filter_map(|id| self.verify(id).err())
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(LockError { problems }.into())
        }
    }

    /// The locked package `id`, verified against the lock's integrity once
    /// per lock. `id` must be locked.
    fn verify(&self, id: &str) -> Result<Arc<Verified>, String> {
        let cached = self.verified_package(id);
        if let Some(verified) = cached {
            return Ok(verified);
        }
        let locked = &self.lockfile.packages[id];
        let (dir, files) = super::fs_ops::verify_package_files(id, locked, &self.packages_dir)?;
        let within = dir
            .strip_prefix(&self.packages_dir)
            .map_err(|_| {
                format!(
                    "{id} is not installed under {}",
                    self.packages_dir.display()
                )
            })?
            .to_path_buf();
        let verified = Arc::new(Verified { within, files });
        self.verified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_string(), verified.clone());
        Ok(verified)
    }

    fn verified_package(&self, id: &str) -> Option<Arc<Verified>> {
        self.verified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// The version a resolution of `reference` (package `id`, requirement
    /// `requirement`) under `packages_dir` must use, its bytes verified.
    /// `Ok(None)` when this lock does not govern it: another packages dir,
    /// or a package it does not lock.
    pub(crate) fn admit(
        &self,
        packages_dir: &Path,
        id: &str,
        requirement: &VersionReq,
        reference: &dyn std::fmt::Display,
    ) -> Result<Option<Version>, String> {
        let Some(version) = self.locked_version(packages_dir, id, reference)? else {
            return Ok(None);
        };
        if !requirement.matches(&version) {
            return Err(self.refusal(
                reference,
                format!("the lockfile locks {id}@{version}, which does not satisfy {requirement}"),
            ));
        }
        Ok(Some(version))
    }

    /// The version this lock locks `id` to under `packages_dir`, its bytes
    /// verified, whatever requirement will be matched against it. `Ok(None)`
    /// when this lock does not govern it: another packages dir, or a package
    /// it does not lock.
    pub(crate) fn locked_version(
        &self,
        packages_dir: &Path,
        id: &str,
        reference: &dyn std::fmt::Display,
    ) -> Result<Option<Version>, String> {
        if !same_dir(packages_dir, &self.packages_dir) {
            return Ok(None);
        }
        let Some(locked) = self.lockfile.packages.get(id) else {
            return Ok(None);
        };
        let version = Version::parse(&locked.version).map_err(|err| {
            self.refusal(
                reference,
                format!("{id} is locked to invalid version: {err}"),
            )
        })?;
        self.verify(id).map_err(|problem| {
            self.refusal(reference, format!("lockfile validation failed: {problem}"))
        })?;
        Ok(Some(version))
    }

    fn refusal(&self, reference: &dyn std::fmt::Display, why: String) -> String {
        format!(
            "frozen load refused {reference}: {why} (lockfile {}). Update the lockfile with \
             `fyug install`, or load without --frozen",
            self.path.display()
        )
    }

    /// Checks `file`, which a governed ref resolved to after [`Self::admit`]
    /// admitted its package: it must be one the verified integrity covered,
    /// and still hold the bytes verified.
    pub(crate) fn admit_file(
        &self,
        file: &Path,
        reference: &dyn std::fmt::Display,
    ) -> Result<(), String> {
        let expected = self
            .expected_digest(file)
            .unwrap_or_else(|| Err(self.uncovered(reference)))?;
        if digest_file(file)? != expected {
            return Err(self.changed(reference));
        }
        Ok(())
    }

    /// The SHA-256 a governed load must read at `file`, when it lies in the
    /// dir of a package this lock locks, however its path is spelled: the
    /// digest verified for it in the locked version, or a refusal when it is
    /// not one of that version's verified files (another version's, one the
    /// integrity skips) or the version does not verify. `None` for any other
    /// file, which this lock does not govern.
    pub(crate) fn expected_digest(&self, file: &Path) -> Option<Result<String, String>> {
        let relative = self.package_relative(file)?;
        let Some(Component::Normal(id)) = relative.components().next() else {
            return None;
        };
        let id = id.to_str()?;
        self.lockfile.packages.get(id)?;
        let refused = |why: String| {
            format!(
                "frozen load refused {}: {why} (lockfile {})",
                file.display(),
                self.path.display()
            )
        };
        Some(
            self.verify(id)
                .map_err(|problem| refused(format!("lockfile validation failed: {problem}")))
                .and_then(|package| {
                    let inside = relative.strip_prefix(&package.within).map_err(|_| {
                        let locked = &self.lockfile.packages[id].version;
                        refused(format!(
                            "it is not in {id}@{locked}, the version the lockfile locks"
                        ))
                    })?;
                    package
                        .digest_at(inside)
                        .map(str::to_string)
                        .ok_or_else(|| self.uncovered(&file.display()))
                }),
        )
    }

    /// `file` relative to the packages dir, when it lies in it: as spelled,
    /// when that is the configured or the canonical spelling of the dir
    /// followed by a locked id and plain names, else as the filesystem
    /// names it, with its parent's links, `..` and case resolved
    /// (`packs/../packs/<id>`, `packs/<ID>` on a case-insensitive volume, a
    /// path relative to the working dir).
    /// Only the parent is resolved, so a link inside a package still names
    /// a file the integrity skipped.
    fn package_relative(&self, file: &Path) -> Option<PathBuf> {
        let as_spelled = |relative: &Path| {
            let mut parts = relative.components();
            matches!(parts.next(), Some(Component::Normal(id))
                if id.to_str().is_some_and(|id| self.lockfile.packages.contains_key(id)))
                && parts.all(|part| matches!(part, Component::Normal(_)))
        };
        let canonical_packages = self.canonical_packages();
        let spellings = std::iter::once(self.packages_dir.as_path()).chain(canonical_packages);
        for dir in spellings {
            match file.strip_prefix(dir) {
                Ok(relative) if as_spelled(relative) => return Some(relative.to_path_buf()),
                Ok(_) => break,
                Err(_) => {}
            }
        }
        // A bare file name's parent is the working dir.
        let parent = file
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        let canonical = std::fs::canonicalize(parent.unwrap_or(Path::new(".")))
            .ok()?
            .join(file.file_name()?);
        let relative = canonical.strip_prefix(canonical_packages?).ok()?;
        Some(relative.to_path_buf())
    }

    /// The packages dir with every link resolved. It may be created after
    /// the lock was found (by a first install, say), so it is looked for
    /// until it exists.
    fn canonical_packages(&self) -> Option<&Path> {
        if self.canonical_packages.get().is_none() {
            let dir = std::fs::canonicalize(&self.packages_dir).ok()?;
            let _ = self.canonical_packages.set(dir);
        }
        self.canonical_packages.get().map(PathBuf::as_path)
    }

    /// Whether `other` governs as this lock does: the same lockfile, the
    /// same content, over the same packages dir.
    pub(super) fn same_policy(&self, other: &FrozenLock) -> bool {
        self.path == other.path
            && self.lockfile == other.lockfile
            && same_dir(&self.packages_dir, &other.packages_dir)
    }

    fn uncovered(&self, what: &dyn std::fmt::Display) -> String {
        format!(
            "frozen load refused {what}: it is not among the files the lockfile's integrity \
             covers, such as a symlink or a file under .git (lockfile {})",
            self.path.display()
        )
    }

    /// The refusal for a file whose bytes changed since they were verified.
    pub(crate) fn changed(&self, what: &dyn std::fmt::Display) -> String {
        format!(
            "frozen load refused {what}: its bytes changed since the lockfile verified them \
             (lockfile {}). Update the lockfile with `fyug install`, or load without --frozen",
            self.path.display()
        )
    }
}

impl Verified {
    /// The verified digest of the file at `relative` inside the package,
    /// when it is one of the files the integrity hashed.
    fn digest_at(&self, relative: &Path) -> Option<&str> {
        let mut parts = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_str()?),
                _ => return None,
            }
        }
        self.files.get(&parts.join("/")).map(String::as_str)
    }
}

/// SHA-256 of the file at `path`, read under the same bound as the integrity
/// hash.
fn digest_file(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    crate::pkg::read_limit::HashedFile::open(path)
        .and_then(|file| file.stream(|chunk| hasher.update(chunk)))
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    Ok(crate::hex::lower_hex(&hasher.finalize()))
}

/// Whether two spellings name one packages dir. Equal as written in every
/// host (both come from `default_packages_dir`), so the filesystem is asked
/// only when they differ.
fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

#[cfg(test)]
mod tests;
