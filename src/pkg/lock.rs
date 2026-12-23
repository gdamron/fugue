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
mod fs_ops;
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
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use governing::with_governing;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use governing::{changes_policy, check_bytes};
#[cfg(not(target_arch = "wasm32"))]
pub use governing::{govern, govern_here, governing, Governance};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod fs_tests;
#[cfg(test)]
mod tests;
