//! Slices read from the sample pack an asset lies in.

use super::SampleSlice;

/// A file of the package a sample lies in, read once and checked against a
/// governing lockfile (see [`crate::pkg::lock::check_bytes`]): a frozen
/// session slices only by the sidecar it verified.
#[cfg(not(target_arch = "wasm32"))]
fn read_package_file(path: &std::path::Path) -> Result<String, String> {
    let bytes = crate::pkg::read_limit::read_document(path).map_err(|err| err.to_string())?;
    crate::pkg::lock::check_bytes(path, &bytes)?;
    String::from_utf8(bytes).map_err(|err| err.to_string())
}

/// The slices the sample pack holding `source` lists for it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn slices_from_sample_pack(source: &str) -> Result<Vec<SampleSlice>, String> {
    use std::path::{Path, PathBuf};

    if source.starts_with("http://") || source.starts_with("https://") {
        return Err("sample_slicer: remote assets require explicit 'slices'".to_string());
    }

    let authored_path = Path::new(source);
    let asset_path =
        std::fs::canonicalize(authored_path).unwrap_or_else(|_| PathBuf::from(authored_path));
    for root in asset_path.parent().into_iter().flat_map(Path::ancestors) {
        let package_path = root.join("fugue.pkg.json");
        if !package_path.is_file() {
            continue;
        }
        let failed = |path: &Path, err: String| {
            format!("sample_slicer: failed to load {}: {}", path.display(), err)
        };
        let package = read_package_file(&package_path)
            .and_then(|text| crate::pkg::parse_str(&text).map_err(|err| err.to_string()))
            .map_err(|err| failed(&package_path, err))?;
        let crate::pkg::EntrySpec::SamplePack { samples } = package.entry else {
            continue;
        };
        let relative = asset_path.strip_prefix(root).map_err(|_| {
            format!(
                "sample_slicer: asset {} is outside package {}",
                asset_path.display(),
                root.display()
            )
        })?;
        let relative = relative.to_string_lossy().replace('\\', "/");
        let manifest_path = root.join(samples);
        let manifest = read_package_file(&manifest_path)
            .and_then(|text| {
                crate::pkg::parse_sample_pack_str(&text).map_err(|err| err.to_string())
            })
            .map_err(|err| failed(&manifest_path, err))?;
        let file = manifest
            .files
            .iter()
            .find(|file| file.path == relative)
            .ok_or_else(|| {
                format!(
                    "sample_slicer: '{}' is not listed in {}",
                    relative,
                    manifest_path.display()
                )
            })?;
        return Ok(file.slices.clone());
    }

    Err(
        "sample_slicer: config requires 'slices' when the asset is not in a sample-pack"
            .to_string(),
    )
}

#[cfg(target_arch = "wasm32")]
pub(super) fn slices_from_sample_pack(_source: &str) -> Result<Vec<SampleSlice>, String> {
    Err("sample_slicer: wasm assets require explicit 'slices'".to_string())
}
