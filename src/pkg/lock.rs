//! `fugue.lock.json` — the reproducible-install lockfile.
//!
//! The lockfile pins every installed (β) package to a concrete resolved
//! version, the source it was fetched from, and an integrity hash over the
//! installed directory contents. `fyug install` writes it (see the
//! `fugue-cli` `lockwrite` module) and invention loaders [`verify`] it so a
//! tampered or missing package is caught before audio starts.
//!
//! [`verify`]: Lockfile::verify
//!
//! The schema is intentionally small and stable; see `src/pkg/README.md` for
//! the surrounding package model. Version 1 lockfiles (pre-integrity) are read
//! and upgraded in memory so older projects keep loading.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Current lockfile schema version.
pub const LOCKFILE_VERSION: u32 = 2;

/// Conventional lockfile filename (next to an invention or in the data dir).
pub const LOCKFILE_NAME: &str = "fugue.lock.json";

/// Where a locked package was resolved from.
///
/// Serializes as an externally-tagged object, e.g.
/// `{ "registry": { "id": "...", "version": "..." } }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockSource {
    /// Resolved through the (stubbed) hosted registry index.
    Registry { id: String, version: String },
    /// Cloned from a git repository, optionally at a ref.
    Git {
        repository: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference: Option<String>,
    },
    /// Installed from a local directory.
    Local { path: String },
}

impl LockSource {
    /// Parse a legacy v1 `source` string (`local:…`, `github:repo[@ref]`, or
    /// `id@version`) into a structured source. Used only for v1 upgrade.
    pub fn parse_legacy(raw: &str) -> Self {
        if let Some(path) = raw.strip_prefix("local:") {
            return LockSource::Local {
                path: path.to_string(),
            };
        }
        if let Some(rest) = raw.strip_prefix("github:") {
            return match rest.split_once('@') {
                Some((repository, reference)) => LockSource::Git {
                    repository: repository.to_string(),
                    reference: Some(reference.to_string()),
                },
                None => LockSource::Git {
                    repository: rest.to_string(),
                    reference: None,
                },
            };
        }
        match raw.split_once('@') {
            Some((id, version)) if !id.is_empty() && !version.is_empty() => LockSource::Registry {
                id: id.to_string(),
                version: version.to_string(),
            },
            _ => LockSource::Local {
                path: raw.to_string(),
            },
        }
    }
}

/// One resolved package entry. The package id is the map key in
/// [`Lockfile::packages`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedPackage {
    /// Resolved semver of the package.
    pub version: String,
    /// Package kind (`module`, `development`, …) as a string.
    pub kind: String,
    /// Where the package came from.
    pub source: LockSource,
    /// `sha256:<hex>` over the installed directory contents. Empty only for
    /// entries upgraded from a v1 lockfile that predates integrity hashing.
    pub integrity: String,
    /// Absolute install path (informational; [`Lockfile::verify`] derives the
    /// canonical path from the packages dir instead).
    pub path: PathBuf,
    /// Resolved dependency edges as `id@version` strings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    /// Each installed file's `sha256:<hex>`, by its relative path, for a
    /// package fetched file by file against a hash-pinned index (a sample
    /// package from a package CDN). Empty, and left out, for every other
    /// install; `integrity` covers the files either way.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
}

/// The parsed `fugue.lock.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lockfile {
    /// Schema version. Always [`LOCKFILE_VERSION`] after construction/upgrade.
    pub version: u32,
    /// Explicitly-installed package ids (graph roots).
    #[serde(default)]
    pub roots: Vec<String>,
    /// All locked packages keyed by id (sorted on write via `BTreeMap`).
    #[serde(default)]
    pub packages: BTreeMap<String, LockedPackage>,
}

impl Default for Lockfile {
    fn default() -> Self {
        Self {
            version: LOCKFILE_VERSION,
            roots: Vec::new(),
            packages: BTreeMap::new(),
        }
    }
}

impl Lockfile {
    /// A new, empty v2 lockfile.
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse a lockfile from raw bytes, upgrading v1 documents in memory.
    pub fn from_slice(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        let value: serde_json::Value = serde_json::from_slice(bytes)?;
        let version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
        match version {
            2 => Ok(serde_json::from_value(value)?),
            1 => Self::from_v1(&value),
            other => Err(format!("unsupported lockfile version {other}").into()),
        }
    }

    /// Upgrade a v1 document (`{version,kind,source:string,path}` entries, no
    /// integrity) into the in-memory v2 shape. Integrity is left empty so a
    /// frozen load reports it as unverifiable until `fyug install` refreshes.
    fn from_v1(value: &serde_json::Value) -> Result<Self, Box<dyn Error>> {
        let mut lock = Lockfile::new();
        if let Some(packages) = value.get("packages").and_then(|p| p.as_object()) {
            for (id, entry) in packages {
                let version = entry
                    .get("version")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let kind = entry
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let source = entry
                    .get("source")
                    .and_then(|v| v.as_str())
                    .map(LockSource::parse_legacy)
                    .unwrap_or(LockSource::Local {
                        path: String::new(),
                    });
                let path = entry
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(PathBuf::from)
                    .unwrap_or_default();
                lock.packages.insert(
                    id.clone(),
                    LockedPackage {
                        files: Default::default(),
                        version,
                        kind,
                        source,
                        integrity: String::new(),
                        path,
                        dependencies: Vec::new(),
                    },
                );
            }
        }
        Ok(lock)
    }

    /// Serialize to deterministic pretty JSON with a trailing newline. Package
    /// keys are sorted (`BTreeMap`) and roots are sorted/deduped.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut out = self.clone();
        out.version = LOCKFILE_VERSION;
        out.roots.sort();
        out.roots.dedup();
        let mut bytes = serde_json::to_vec_pretty(&out)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Insert or replace a package entry.
    pub fn upsert(&mut self, id: impl Into<String>, package: LockedPackage) {
        self.packages.insert(id.into(), package);
    }

    /// Merge a batch of resolved package entries and graph roots into this
    /// lockfile, replacing any existing entries for the same ids.
    pub fn merge(&mut self, entries: Vec<(String, LockedPackage)>, roots: &[String]) {
        for (id, package) in entries {
            self.upsert(id, package);
        }
        for id in roots {
            self.add_root(id.clone());
        }
    }

    /// Record an explicitly-installed package id as a graph root.
    pub fn add_root(&mut self, id: impl Into<String>) {
        let id = id.into();
        if !self.roots.contains(&id) {
            self.roots.push(id);
        }
    }
}

/// Aggregated lockfile validation failure, naming each offending package.
#[derive(Debug)]
pub struct LockError {
    /// One human-readable problem per failing package.
    pub problems: Vec<String>,
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lockfile validation failed:\n  - {}",
            self.problems.join("\n  - ")
        )
    }
}

impl Error for LockError {}

#[cfg(not(target_arch = "wasm32"))]
mod fs_ops {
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
        pub fn verify_first(
            candidates: &[PathBuf],
            packages_dir: &Path,
        ) -> Result<(), Box<dyn Error>> {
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
    fn locked_dir(
        id: &str,
        package: &LockedPackage,
        packages_dir: &Path,
    ) -> Result<PathBuf, String> {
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
    fn collect_files(
        root: &Path,
        current: &Path,
        out: &mut Vec<String>,
    ) -> Result<(), Box<dyn Error>> {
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
}

#[cfg(not(target_arch = "wasm32"))]
pub use fs_ops::{compute_file_hashes, compute_integrity, integrity_files};

#[cfg(not(target_arch = "wasm32"))]
mod frozen;
#[cfg(not(target_arch = "wasm32"))]
mod governing;
mod policy;
#[cfg(not(target_arch = "wasm32"))]
mod scoped;

pub(crate) use policy::BuildPolicy;

#[cfg(not(target_arch = "wasm32"))]
pub use frozen::FrozenLock;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use governing::{changes_policy, check_bytes};
#[cfg(not(target_arch = "wasm32"))]
pub use governing::{govern, govern_here, governing, Governance};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use governing::{ungoverned_here, with_governing};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Lockfile {
        let mut lock = Lockfile::new();
        lock.add_root("fugue.demo.reverb");
        lock.upsert(
            "fugue.demo.reverb",
            LockedPackage {
                files: Default::default(),
                version: "1.2.3".into(),
                kind: "module".into(),
                source: LockSource::Registry {
                    id: "fugue.demo.reverb".into(),
                    version: "1.2.3".into(),
                },
                integrity: "sha256:abc".into(),
                path: PathBuf::from("/packs/fugue.demo.reverb/1.2.3"),
                dependencies: vec!["fugue.demo.util@0.4.0".into()],
            },
        );
        lock
    }

    #[test]
    fn round_trips_through_bytes() {
        let lock = sample();
        let bytes = lock.to_bytes().unwrap();
        let parsed = Lockfile::from_slice(&bytes).unwrap();
        assert_eq!(lock, parsed);
    }

    #[test]
    fn serializes_deterministically_with_trailing_newline() {
        let bytes = sample().to_bytes().unwrap();
        assert_eq!(*bytes.last().unwrap(), b'\n');
        // Stable across repeated serialization.
        assert_eq!(bytes, sample().to_bytes().unwrap());
    }

    #[test]
    fn upgrades_v1_lockfile() {
        let v1 = br#"{
            "version": 1,
            "packages": {
                "fugue.demo.reverb": {
                    "version": "1.2.3",
                    "kind": "module",
                    "source": "github:ilusiv/demo@v1.2.3",
                    "path": "/packs/fugue.demo.reverb/1.2.3"
                }
            }
        }"#;
        let lock = Lockfile::from_slice(v1).unwrap();
        assert_eq!(lock.version, LOCKFILE_VERSION);
        let entry = &lock.packages["fugue.demo.reverb"];
        assert_eq!(entry.version, "1.2.3");
        assert_eq!(entry.integrity, "");
        assert_eq!(
            entry.source,
            LockSource::Git {
                repository: "ilusiv/demo".into(),
                reference: Some("v1.2.3".into()),
            }
        );
    }

    #[test]
    fn parses_legacy_sources() {
        assert_eq!(
            LockSource::parse_legacy("local:/tmp/pkg"),
            LockSource::Local {
                path: "/tmp/pkg".into()
            }
        );
        assert_eq!(
            LockSource::parse_legacy("fugue.demo.util@0.4.0"),
            LockSource::Registry {
                id: "fugue.demo.util".into(),
                version: "0.4.0".into()
            }
        );
        assert_eq!(
            LockSource::parse_legacy("github:ilusiv/demo"),
            LockSource::Git {
                repository: "ilusiv/demo".into(),
                reference: None
            }
        );
    }

    #[test]
    fn rejects_unknown_version() {
        let err = Lockfile::from_slice(br#"{"version": 99}"#).unwrap_err();
        assert!(err.to_string().contains("unsupported lockfile version"));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod fs_tests {
    use super::*;
    use std::fs;

    fn write_pkg(
        root: &std::path::Path,
        id: &str,
        version: &str,
        body: &str,
    ) -> std::path::PathBuf {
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
}
