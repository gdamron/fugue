//! The fingerprints a walk records.

use super::super::cache;
use super::*;

impl ContentRoots {
    /// Validate and fingerprint a local asset. JSON/text assets are documents
    /// (read whole, 16 MiB); audio is stream-hashed under the audio cap, the
    /// same rule `compute_integrity` applies to package files.
    pub(super) fn local_asset(
        &self,
        relative: &str,
        audio: bool,
        parent: &Path,
        root: &Path,
        manifest: Option<&PackageManifest>,
        closure: &mut Closure,
    ) -> Result<()> {
        let path = contained(root, &parent.join(relative))?;
        if audio {
            // Opening checks the cap. Inside a package the bytes are covered by
            // its integrity hash, so only workspace audio is hashed here.
            let file = open_audio_asset(&path)?;
            let metadata = file.metadata().clone();
            let hashing = closure.hashing;
            let digest =
                || cache::file_digest(&path, &metadata, hashing, || hash_audio_asset(file));
            self.fingerprint_file(&path, root, digest, manifest, closure)?;
        } else {
            let bytes = read_file(&path)?;
            self.fingerprint_file(&path, root, || Ok(hash(&bytes)), manifest, closure)?;
            self.fingerprint_checkout_bytes(&path, root, &bytes, closure)?;
        }
        push_unique(&mut closure.assets, relative.into());
        Ok(())
    }

    pub(super) fn fingerprint_file(
        &self,
        path: &Path,
        root: &Path,
        digest: impl FnOnce() -> Result<String>,
        manifest: Option<&PackageManifest>,
        closure: &mut Closure,
    ) -> Result<()> {
        if manifest.is_none()
            && path.starts_with(
                canonical(&self.workspace, "content_not_found")
                    .unwrap_or_else(|_| self.workspace.clone()),
            )
        {
            let workspace = canonical(&self.workspace, "content_not_found")?;
            let relative = path
                .strip_prefix(workspace)
                .map_err(|e| err("outside_root", e))?;
            closure
                .fingerprints
                .insert(format!("file:{}", relative.to_string_lossy()), digest()?);
        } else if manifest.is_none() {
            // Local files in a package are covered by its complete integrity hash.
            contained(root, path)?;
        }
        Ok(())
    }

    /// The package id when `root` is a source checkout (`<packages>/<id>`).
    /// Its files can change in place, so the bytes actually parsed are
    /// fingerprinted as well: the package hash is taken after those reads and
    /// could describe a later revision than the one loaded.
    fn checkout_id(&self, root: &Path) -> Option<String> {
        let packages = canonical(&self.packages, "content_not_found").ok()?;
        let root = canonical(root, "content_not_found").ok()?;
        let id = root.strip_prefix(&packages).ok()?.to_str()?;
        (root.parent() == Some(packages.as_path()) && pkg::is_source_checkout(&packages, id))
            .then(|| id.to_string())
    }

    pub(super) fn fingerprint_checkout_bytes(
        &self,
        path: &Path,
        root: &Path,
        bytes: &[u8],
        closure: &mut Closure,
    ) -> Result<()> {
        if let Some(id) = self.checkout_id(root) {
            let relative = path
                .strip_prefix(canonical(root, "content_not_found")?)
                .map_err(|e| err("outside_root", e))?;
            let key = format!("checkout:{id}:{}", relative.to_string_lossy());
            record_checkout_read(closure, key, hash(bytes))?;
        }
        Ok(())
    }

    pub(super) fn package_integrity(
        &self,
        root: &Path,
        manifest: &PackageManifest,
        closure: &mut Closure,
    ) -> Result<()> {
        let checkout = self.checkout_id(root);
        if let Some(id) = &checkout {
            // The manifest as parsed, for the same reason as its documents.
            let parsed = serde_json::to_vec(manifest).map_err(|e| err("invalid_content", e))?;
            record_checkout_read(closure, format!("checkout-manifest:{id}"), hash(&parsed))?;
        }
        let key = format!("package:{}@{}", manifest.id, manifest.version);
        // One hash per package per closure: a multi-zone sample instrument names
        // the same sample library once per zone.
        if closure.fingerprints.contains_key(&key) {
            return Ok(());
        }
        contained(&self.packages, root)?;
        let integrity = cache::package_integrity(root, closure.hashing, || {
            pkg::compute_integrity(root).map_err(|e| {
                match pkg::read_limit::find_too_large(e.as_ref()) {
                    Some(too_large) => err("file_too_large", too_large),
                    None => err("catalog_unavailable", e),
                }
            })
        })?;
        // A receipt records an install; one left from an earlier install of
        // this version says nothing about a checkout edited in place.
        let receipt = match checkout {
            Some(_) => None,
            None => read_receipt(&self.packages, &manifest.id, &manifest.version)?,
        };
        if let Some(receipt) = receipt {
            if receipt.package.integrity != integrity {
                return Err(err("integrity_mismatch", "Installed package differs from its install receipt; reinstall the original version"));
            }
        }
        for location in [
            root.join(pkg::LOCKFILE_NAME),
            self.packages
                .parent()
                .unwrap_or(&self.packages)
                .join(pkg::LOCKFILE_NAME),
        ] {
            if let Some(lock) = read_lock(&location)? {
                if let Some(pin) = lock
                    .packages
                    .get(&manifest.id)
                    .filter(|p| p.version == manifest.version && !p.integrity.is_empty())
                {
                    if pin.integrity != integrity {
                        return Err(err(
                            "integrity_mismatch",
                            "Installed package differs from its lock integrity",
                        ));
                    }
                }
            }
        }
        closure.fingerprints.insert(key, integrity);
        Ok(())
    }
}
