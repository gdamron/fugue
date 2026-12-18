//! Package samples a host hands the engine as bytes, for an engine with no
//! package cache to read them from (the browser engine).
//!
//! A host provides each file of a package it carries, named by the package
//! id, its version and the file's path in it. A document's package ref
//! (`id@requirement:file`) then resolves to the highest provided version of
//! that file whose version meets the requirement, and the sample loads from
//! the provided bytes through the shared decoder and cache. Unlike the
//! package cache, which picks the highest installed version and then needs
//! the file in it, a version counts only for the files provided at it: a
//! host may provide just the files a piece plays.
//!
//! The resolved source is itself a package ref pinned to the version
//! (`id@=version:file`), so resolving it again names the same sample.
//!
//! A file is decoded as it is provided and held once, as its decoded frames
//! at its own rate: every engine rate's buffer reads those frames, and the
//! bytes are not kept. What is kept of them is their length and a hash,
//! enough to tell the same file provided again from other bytes.
//! Everything here runs on a control thread: providing, resolving and
//! reading the frames all happen while a module builds or a write loads.
//!
//! An engine can also take a file another engine decoded, as its frames
//! (see [`in_pieces`]), and holds it the same way.

// Only the browser engine provides and resolves; native builds read the
// package cache, and reach this only through tests.
#![cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]

pub(crate) mod in_pieces;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use semver::{Version, VersionReq};

use super::decode;
use super::store::Frames;
use crate::audio_thread::ControlLock;
use crate::pkg::PackageAudioRef;

/// The largest file one provided sample may be: the cap the package cache
/// reads an audio asset under.
pub(crate) const MAX_PROVIDED_BYTES: usize =
    crate::pkg::read_limit::AUDIO_ASSET_READ_LIMIT as usize;

/// A provided file as held: decoded, at its own rate.
#[derive(Clone)]
pub(super) struct Held {
    pub(super) frames: Arc<Frames>,
    pub(super) sample_rate: u32,
    fingerprint: Fingerprint,
}

/// What is kept of a provided file's bytes: their length and a 64-bit hash
/// of them. The host checks each file against its SHA-256 before providing
/// it; this only tells a file provided again from other bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    len: usize,
    hash: u64,
}

impl Fingerprint {
    fn of(bytes: &[u8]) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self {
            len: bytes.len(),
            hash: hasher.finish(),
        }
    }

    /// Refuses `other`, the bytes `source` is provided with again, unless
    /// they are the bytes it is held with.
    fn unchanged(self, other: Self, source: &str) -> Result<(), String> {
        if self == other {
            Ok(())
        } else {
            Err(format!(
                "sample {source} was already provided with other bytes; a package version's \
                 files do not change"
            ))
        }
    }
}

/// Provided files by package id, then version, then path.
type Provided = BTreeMap<String, BTreeMap<Version, BTreeMap<String, Held>>>;

static PROVIDED: ControlLock<Provided> = ControlLock::new(BTreeMap::new());

fn provided() -> std::sync::MutexGuard<'static, Provided> {
    PROVIDED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Decodes `bytes` and records them as the file `path` of package `id` at
/// `version`.
/// Returns the source the file now resolves to (`id@=version:path`).
/// Providing a file again with the same bytes changes nothing; other bytes
/// for a file already provided are refused, since a published version's
/// files never change and its decode may already be cached.
#[cfg(test)]
pub(crate) fn provide(
    id: &str,
    version: &str,
    path: &str,
    bytes: Vec<u8>,
) -> Result<String, String> {
    record(id, version, path, bytes).map(|(source, _)| source)
}

/// Records a file as `provide` does, also saying whether the file is new here
/// (`false` when the same bytes were already provided). A new file is
/// decoded here, outside the lock, and its bytes are dropped once it has
/// been; bytes that do not decode are refused, naming the file, and nothing
/// is recorded.
pub(crate) fn record(
    id: &str,
    version: &str,
    path: &str,
    bytes: Vec<u8>,
) -> Result<(String, bool), String> {
    let (version, source) = named(id, version, path)?;
    within_limit(&source, bytes.len())?;
    let fingerprint = Fingerprint::of(&bytes);
    if let Some(held) = held(&source) {
        return (held.fingerprint.unchanged(fingerprint, &source)).map(|()| (source, false));
    }
    let size = Some(bytes.len() as u64);
    let decoded = decode::decode(&source, Box::new(std::io::Cursor::new(bytes)), size)
        .map_err(|err| format!("sample {source} did not load: {err}"))?;
    let held = Held {
        frames: Arc::new(decoded.frames),
        sample_rate: decoded.sample_rate,
        fingerprint,
    };
    keep(id, version, path, &source, held).map(|new| (source, new))
}

/// Holds `held` as the file `path` of package `id` at `version`, which
/// `source` names: whether it is new here, or the refusal of other bytes
/// than it is already held with.
fn keep(id: &str, version: Version, path: &str, source: &str, held: Held) -> Result<bool, String> {
    let mut provided = provided();
    let files = provided
        .entry(id.to_string())
        .or_default()
        .entry(version)
        .or_default();
    // Another thread may have provided the file since the caller looked.
    match files.get(path) {
        Some(other) => (other.fingerprint.unchanged(held.fingerprint, source)).map(|()| false),
        None => {
            files.insert(path.to_string(), held);
            Ok(true)
        }
    }
}

/// Forgets the file `source` names, if it was provided (a provide whose
/// bytes did not decode, say).
pub(crate) fn withdraw(source: &str) {
    let Some((id, version, path)) = parts(source) else {
        return;
    };
    let mut provided = provided();
    if let Some(versions) = provided.get_mut(&id) {
        if let Some(files) = versions.get_mut(&version) {
            files.remove(&path);
            if files.is_empty() {
                versions.remove(&version);
            }
        }
        if versions.is_empty() {
            provided.remove(&id);
        }
    }
}

/// The provided file `reference` resolves to: the highest provided version
/// of its package that meets its requirement and has its file, as a pinned
/// source. `None` when no provided file matches.
pub(crate) fn resolve(reference: &PackageAudioRef) -> Option<String> {
    let requirement = VersionReq::parse(&reference.requirement).ok()?;
    let provided = provided();
    let (version, _) = provided
        .get(&reference.id)?
        .iter()
        .rev()
        .find(|(version, files)| {
            requirement.matches(version) && files.contains_key(&reference.path)
        })?;
    Some(pinned(&reference.id, version, &reference.path))
}

/// The file provided for a pinned `source`, as held, if it names one.
pub(super) fn held(source: &str) -> Option<Held> {
    let (id, version, path) = parts(source)?;
    provided().get(&id)?.get(&version)?.get(&path).cloned()
}

/// Why a package ref did not resolve on an engine whose samples are
/// provided: the files of its package that were, or that none were.
pub(crate) fn unresolved(reference: &PackageAudioRef) -> String {
    let provided = provided();
    let versions = provided
        .get(&reference.id)
        .map(|versions| {
            versions
                .keys()
                .map(Version::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    if versions.is_empty() {
        format!(
            "package sample '{reference}' was not provided to this engine: no file of \
             package '{}' was",
            reference.id
        )
    } else {
        format!(
            "package sample '{reference}' was not provided to this engine: package '{}' was \
             provided at {versions}, without that file at a version meeting '{}'",
            reference.id, reference.requirement
        )
    }
}

/// The version and pinned source of the file `path` of package `id` at
/// `version`, or why they name no package file.
fn named(id: &str, version: &str, path: &str) -> Result<(Version, String), String> {
    let version = Version::parse(version)
        .map_err(|err| format!("package version '{version}' is not a version: {err}"))?;
    let source = pinned(id, &version, path);
    if PackageAudioRef::parse(&source).is_none() {
        return Err(format!(
            "'{id}' and '{path}' do not name a package file (an id of letters, digits, '.', \
             '-' and '_', and a clean relative path)"
        ));
    }
    Ok((version, source))
}

/// Refuses a file of `len` bytes when that is more than one provided sample
/// may be.
fn within_limit(source: &str, len: usize) -> Result<(), String> {
    if len > MAX_PROVIDED_BYTES {
        return Err(format!(
            "sample {source} is {len} bytes; a provided sample may be at most {MAX_PROVIDED_BYTES}"
        ));
    }
    Ok(())
}

fn pinned(id: &str, version: &Version, path: &str) -> String {
    format!("{id}@={version}:{path}")
}

/// The id, version and path of a pinned source (`id@=version:path`).
fn parts(source: &str) -> Option<(String, Version, String)> {
    let reference = PackageAudioRef::parse(source)?;
    let version = Version::parse(reference.requirement.strip_prefix('=')?).ok()?;
    Some((reference.id, version, reference.path))
}

#[cfg(test)]
#[path = "provided_tests.rs"]
mod tests;
