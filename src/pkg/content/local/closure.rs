//! Validate transitive developments and assets and collect closure fingerprints.

mod fingerprint;

use super::cache::Hashing;
use super::*;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// The module types a development's alias may not take.
static BUILTINS: LazyLock<crate::ModuleRegistry> = LazyLock::new(Default::default);

/// Packages, as (id, exact version), that a host makes available on demand:
/// a dependency on one that is not installed is taken as met while browsing.
pub(super) type OnDemand = BTreeSet<(String, String)>;

/// A document to walk: its file, the root it may not leave, and the manifest
/// of the package it is in (none in the workspace, whose root it then is).
#[derive(Clone, Copy)]
pub(super) struct Source<'a> {
    pub(super) path: &'a Path,
    pub(super) root: &'a Path,
    pub(super) manifest: Option<&'a PackageManifest>,
}

impl<'a> Source<'a> {
    /// The directory the document's relative paths resolve from.
    fn parent(&self) -> &'a Path {
        self.path.parent().unwrap_or(self.root)
    }

    /// The manifest, when this is its entry document.
    fn entry_manifest(&self) -> Option<&'a PackageManifest> {
        self.manifest
            .filter(|manifest| self.root.join(manifest.entry.path()) == self.path)
    }

    /// Whether the manifest, if there is one, declares a dependency `is`
    /// accepts. A workspace document declares none and needs none.
    fn may_use(&self, is: impl Fn(&pkg::DepRef) -> bool) -> bool {
        self.manifest.is_none_or(|manifest| {
            let mut deps = manifest
                .deps
                .iter()
                .filter_map(|dep| pkg::DepRef::parse(dep));
            deps.any(|dep| is(&dep))
        })
    }
}

/// What a document and everything it imports depend on.
#[derive(Default)]
pub(super) struct Closure {
    /// The digest of each file and package read, by a key naming it.
    pub(super) fingerprints: BTreeMap<String, String>,
    pub(super) dependencies: Vec<ContentRef>,
    pub(super) assets: Vec<String>,
}

/// One walk from a document through everything it imports.
pub(super) struct Walk<'a> {
    hashing: Hashing,
    /// Whether the document walked is to load, so its bytes are checked
    /// against a governing lockfile (see [`crate::pkg::lock::check_bytes`]).
    /// The developments it imports are only fingerprinted: those that load
    /// are read again as they load.
    governed: bool,
    /// What a browse may take as met without it installed; empty to load.
    on_demand: &'a OnDemand,
    /// Documents walked so far.
    visits: usize,
    /// The documents being walked now, to find a cycle.
    active: BTreeSet<PathBuf>,
    /// What has been found so far for the document being walked.
    closure: Closure,
}

impl<'a> Walk<'a> {
    pub(super) fn new(hashing: Hashing, governed: bool, on_demand: &'a OnDemand) -> Self {
        Self {
            hashing,
            governed,
            on_demand,
            visits: 0,
            active: BTreeSet::new(),
            closure: Closure::default(),
        }
    }

    /// Everything the walk found.
    pub(super) fn finish(self) -> Closure {
        self.closure
    }

    /// Whether a dependency on `reference` (and `pin`, when a lockfile pins
    /// it) that could not be resolved is one available on demand and simply
    /// absent from `packages`. A version that is there but broken, or a
    /// checkout of the package, keeps its own error.
    fn on_demand(&self, packages: &Path, reference: &PackageAudioRef, pin: Option<&str>) -> bool {
        let Ok(requirement) = semver::VersionReq::parse(&reference.requirement) else {
            return false;
        };
        let package = packages.join(&reference.id);
        self.on_demand.iter().any(|(id, version)| {
            *id == reference.id
                && pin.is_none_or(|pin| pin == version)
                && semver::Version::parse(version).is_ok_and(|v| requirement.matches(&v))
                && !package.join(version).exists()
                && !package.join("fugue.pkg.json").exists()
        })
    }
}

impl ContentRoots {
    /// Reads the document at `source` and walks what it imports, adding all
    /// of it to the walk's closure.
    pub(super) fn walk_document(
        &self,
        source: Source,
        walk: &mut Walk,
        depth: usize,
    ) -> Result<Invention> {
        walk.visits += 1;
        if depth > MAX_DEPTH
            || walk.visits > MAX_FILES
            || walk.closure.fingerprints.len() >= MAX_FILES
        {
            return Err(err(
                "invalid_content",
                "Content dependency closure exceeds 64 levels or 10000 files",
            ));
        }
        let path = contained(source.root, source.path)?;
        let source = Source {
            path: &path,
            ..source
        };
        if !walk.active.insert(path.clone()) {
            return Err(err("invalid_content", "Development dependency cycle"));
        }
        let bytes = read_file(&path)?;
        if walk.governed {
            crate::pkg::lock::check_bytes(&path, &bytes)
                .map_err(|e| err("integrity_mismatch", e))?;
        }
        let document = parse_document(&path, &bytes)?;
        fingerprint::file(source, &path, || Ok(hash(&bytes)), &mut walk.closure)?;
        self.fingerprint_checkout_bytes(&path, source.root, &bytes, &mut walk.closure)?;
        if let Some(manifest) = source.entry_manifest() {
            self.package_integrity(source.root, manifest, walk.hashing, &mut walk.closure)?;
            for dependency in &manifest.deps {
                self.walk_dependency(dependency, source.root, walk, depth)?;
            }
        }
        self.walk_inline(&document, source, walk, depth)?;
        walk.active.remove(&path);
        Ok(document)
    }

    /// Walks one entry of the `deps` of the package at `root`.
    fn walk_dependency(
        &self,
        dependency: &str,
        root: &Path,
        walk: &mut Walk,
        depth: usize,
    ) -> Result<()> {
        let dependency = pkg::DepRef::parse(dependency)
            .ok_or_else(|| err("invalid_content", "Invalid package dependency"))?;
        let manifest_ref = PackageAudioRef {
            id: dependency.id.clone(),
            requirement: dependency.requirement,
            path: "fugue.pkg.json".into(),
        };
        let Some(resolved) = self.resolve_installed(&manifest_ref, root, walk)? else {
            return Ok(());
        };
        let manifest = pkg::parse_path(&resolved.file).map_err(|e| err("invalid_content", e))?;
        self.package_integrity(
            &resolved.install_dir,
            &manifest,
            walk.hashing,
            &mut walk.closure,
        )?;
        if is_content(manifest.kind) {
            let reference = ContentRef::Package {
                package: dependency.id,
                version: resolved.version.to_string(),
            };
            let located = self.locate(&reference, Purpose::Browse)?;
            self.walk_document(located.source(), walk, depth + 1)?;
            push_unique(&mut walk.closure.dependencies, reference);
        }
        Ok(())
    }

    /// The installed package `reference` resolves to from the directory
    /// `parent`, or `None` when it is absent and available on demand.
    fn resolve_installed(
        &self,
        reference: &PackageAudioRef,
        parent: &Path,
        walk: &Walk,
    ) -> Result<Option<pkg::ResolvedPackageAsset>> {
        let pin = self.dependency_pin(parent, &reference.id)?;
        match pkg::select_package_asset(reference, &self.packages, pin.as_deref()) {
            Ok(resolved) => Ok(Some(resolved)),
            Err(_) if walk.on_demand(&self.packages, reference, pin.as_deref()) => Ok(None),
            Err(e) => Err(err("dependency_not_found", e)),
        }
    }

    /// Walks what `document`, read from `source` or declared inline in the
    /// document there, imports: its developments, assets and audio.
    fn walk_inline(
        &self,
        document: &Invention,
        source: Source,
        walk: &mut Walk,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(err(
                "invalid_content",
                "Development nesting exceeds 64 levels",
            ));
        }
        let mut aliases = BTreeSet::new();
        for development in &document.developments {
            if !aliases.insert(&development.name) || BUILTINS.has_type(&development.name) {
                return Err(err(
                    "duplicate_type_name",
                    format!("Choose another development alias: {}", development.name),
                ));
            }
            match (
                &development.reference,
                &development.path,
                &development.definition,
            ) {
                (Some(reference), None, None) => {
                    self.walk_reference(reference, source, walk, depth)?
                }
                (None, Some(path), None) => self.walk_path(path, source, walk, depth)?,
                (None, None, Some(inline)) => self.walk_inline(inline, source, walk, depth + 1)?,
                _ => {
                    return Err(err(
                        "invalid_content",
                        "Development requires exactly one of path, definition or ref",
                    ))
                }
            }
        }
        for asset in document.assets.values() {
            self.document_asset(&asset.path, source, &mut walk.closure)?;
        }
        let mut expanded = document.clone();
        expanded.source_path = Some(source.path.to_path_buf());
        crate::invention::builder::resolve_json_assets(&mut expanded)
            .map_err(|e| err("invalid_content", e))?;
        for module in &mut expanded.modules {
            if !BUILTINS.has_type(&module.module_type) && !aliases.contains(&module.module_type) {
                return Err(err(
                    "invalid_content",
                    format!("Unknown module type: {}", module.module_type),
                ));
            }
            for slot in crate::invention::audio_assets::module_asset_values(&mut module.config) {
                self.walk_audio(slot, source, walk)?;
            }
        }
        Ok(())
    }

    /// Walks a development imported by `ref`.
    fn walk_reference(
        &self,
        reference: &ContentRef,
        source: Source,
        walk: &mut Walk,
        depth: usize,
    ) -> Result<()> {
        validate_reference(reference)?;
        if source.manifest.is_some() {
            let ContentRef::Package { package, version } = reference else {
                return Err(err(
                    "outside_root",
                    "Package dependencies cannot reference workspace files",
                ));
            };
            let version = semver::Version::parse(version).map_err(|e| err("invalid_request", e))?;
            let declared = source.may_use(|dep| {
                dep.id == *package
                    && semver::VersionReq::parse(&dep.requirement)
                        .is_ok_and(|requirement| requirement.matches(&version))
            });
            if !declared {
                return Err(err(
                    "dependency_not_found",
                    "Cross-package imports must be declared in manifest deps",
                ));
            }
        }
        let located = self.locate(reference, Purpose::Browse)?;
        let (document, imported) = self.walk_import(located.source(), walk, depth + 1)?;
        if !document.is_development() {
            return Err(err(
                "kind_mismatch",
                "Imported content is not a development",
            ));
        }
        if let ContentRef::Workspace { revision, .. } = reference {
            if revision_of(&imported.fingerprints)? != *revision {
                return Err(err(
                    "stale_reference",
                    "A workspace dependency changed; select its new reference",
                ));
            }
        }
        walk.closure.merge(imported)?;
        push_unique(&mut walk.closure.dependencies, reference.clone());
        Ok(())
    }

    /// Walks a development imported by `path`, from the same root.
    fn walk_path(
        &self,
        relative: &str,
        source: Source,
        walk: &mut Walk,
        depth: usize,
    ) -> Result<()> {
        let path = contained(source.root, &source.parent().join(relative))?;
        let child = Source {
            path: &path,
            ..source
        };
        let (document, imported) = self.walk_import(child, walk, depth + 1)?;
        if !document.is_development() {
            return Err(err("kind_mismatch", "Imported file is not a development"));
        }
        if source.manifest.is_none() {
            let reference = ContentRef::Workspace {
                workspace_path: (path.strip_prefix(source.root))
                    .map_err(|e| err("outside_root", e))?
                    .to_string_lossy()
                    .into_owned(),
                revision: revision_of(&imported.fingerprints)?,
            };
            push_unique(&mut walk.closure.dependencies, reference);
        }
        walk.closure.merge(imported)
    }

    /// Walks an imported document into a closure of its own, whose revision
    /// the import is known by.
    fn walk_import(
        &self,
        source: Source,
        walk: &mut Walk,
        depth: usize,
    ) -> Result<(Invention, Closure)> {
        let importing = std::mem::take(&mut walk.closure);
        let governed = std::mem::replace(&mut walk.governed, false);
        let document = self.walk_document(source, walk, depth)?;
        walk.governed = governed;
        Ok((document, std::mem::replace(&mut walk.closure, importing)))
    }

    /// Walks the audio one module's asset slot names.
    fn walk_audio(&self, slot: &serde_json::Value, source: Source, walk: &mut Walk) -> Result<()> {
        let asset = pkg::AudioAssetRef::deserialize(slot).map_err(|e| err("invalid_content", e))?;
        let text = match asset {
            pkg::AudioAssetRef::Local { path } => return self.audio_asset(&path, source, walk),
            pkg::AudioAssetRef::Text(text) => text,
        };
        let Some(reference) = PackageAudioRef::parse(&text) else {
            return self.audio_asset(&text, source, walk);
        };
        if !source.may_use(|dep| dep.id == reference.id) {
            return Err(err(
                "dependency_not_found",
                "Package audio dependencies must be declared in manifest deps",
            ));
        }
        if let Some(resolved) = self.resolve_installed(&reference, source.parent(), walk)? {
            contained(&resolved.install_dir, &resolved.file)?;
            let manifest = pkg::parse_path(resolved.install_dir.join("fugue.pkg.json"))
                .map_err(|e| err("invalid_content", e))?;
            self.package_integrity(
                &resolved.install_dir,
                &manifest,
                walk.hashing,
                &mut walk.closure,
            )?;
        }
        push_unique(&mut walk.closure.assets, text);
        Ok(())
    }
}

/// The document `bytes`, read from `path`, holds.
fn parse_document(path: &Path, bytes: &[u8]) -> Result<Invention> {
    use crate::invention::file::{decode, DocumentFileError};
    let text = decode(path, bytes).map_err(|e| match e {
        DocumentFileError::ExpandsTooFar { .. } => err("file_too_large", e),
        e => err("invalid_content", e),
    })?;
    let mut document: Invention = serde_json::from_slice(&text)
        .map_err(|e| err("invalid_content", format!("{}: {e}", path.display())))?;
    document.source_path = Some(path.to_path_buf());
    Ok(document)
}

impl Closure {
    /// Adds what an import depends on.
    fn merge(&mut self, imported: Closure) -> Result<()> {
        for (key, digest) in imported.fingerprints {
            if key.starts_with("checkout") {
                self.record_checkout_read(key, digest)?;
            } else {
                self.fingerprints.insert(key, digest);
            }
        }
        for reference in imported.dependencies {
            push_unique(&mut self.dependencies, reference);
        }
        for asset in imported.assets {
            push_unique(&mut self.assets, asset);
        }
        Ok(())
    }

    /// Record the digest of a checkout file as one read of it parsed it. Every
    /// read in a closure must see the same bytes: a file edited between two reads
    /// (an entry also declared as its own asset, say) is stale, never re-recorded.
    fn record_checkout_read(&mut self, key: String, digest: String) -> Result<()> {
        match self.fingerprints.get(&key) {
            Some(seen) if *seen != digest => Err(err(
                "stale_reference",
                "Content changed while loading; inspect and retry",
            )),
            _ => {
                self.fingerprints.insert(key, digest);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkout_file_read_twice_with_different_bytes_is_stale() {
        let mut closure = Closure::default();
        let key = || "checkout:fugue.a.b:invention.json".to_string();
        closure.record_checkout_read(key(), hash(b"A")).unwrap();
        closure.record_checkout_read(key(), hash(b"A")).unwrap();
        let stale = closure.record_checkout_read(key(), hash(b"B")).unwrap_err();
        assert_eq!(stale.code, "stale_reference");
        assert_eq!(closure.fingerprints[&key()], hash(b"A"));

        let mut child = Closure::default();
        child.fingerprints.insert(key(), hash(b"B"));
        let stale = closure.merge(child).unwrap_err();
        assert_eq!(stale.code, "stale_reference");
    }
}
