//! Saving a declarative invention document back to disk.
//!
//! The runtime retains the authored document alongside the built graph (see
//! [`crate::RuntimeState::document`]); this module writes that document to a
//! file so live mutations round-trip losslessly to the invention format.

use std::path::{Path, PathBuf};

use crate::invention::audio_assets::{
    audio_slots, is_relative_path, module_asset_values, Declarations,
};
use crate::invention::reload::LoadedDevelopments;
use crate::invention::staged_file::StagedFile;
use crate::Invention;

impl Invention {
    /// Writes the document to `path` as pretty JSON, in one rename, so a crash
    /// mid-write never leaves half a file there and a save that fails
    /// leaves the file as it was. A file already there keeps its
    /// permissions.
    ///
    /// Relative development, asset and module audio asset paths are
    /// authored relative to the document's `source_path`; when saving to a
    /// different directory they are rebased so the saved file still
    /// resolves them: relative to the target directory when the referenced
    /// file sits under it, absolute otherwise. Documents without a `source_path` are written as-is.
    ///
    /// The saved document declares the minimum core its features need (see
    /// [`Invention::declare_minimum_core`]), so an older core refuses it
    /// rather than dropping what it cannot read.
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<(), Box<dyn std::error::Error>> {
        let path = path.as_ref();
        let mut rebased = self.rebased_for(path)?;
        rebased.declare_minimum_core();
        let mut json = rebased.to_json()?;
        json.push('\n');

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        StagedFile::new(path, json.as_bytes())?.place()?;
        Ok(())
    }

    /// Returns a copy whose relative development and asset paths are rebased
    /// from this document's `source_path` to `target`'s directory.
    fn rebased_for(&self, target: &Path) -> Result<Invention, Box<dyn std::error::Error>> {
        let mut document = self.clone();
        let Some(source_dir) = self.source_path.as_deref().and_then(Path::parent) else {
            return Ok(document);
        };
        let target_dir = absolute_dir(target.parent())?;

        for spec in &mut document.developments {
            if let Some(dev_path) = spec.path.as_mut() {
                *dev_path = rebase(dev_path, source_dir, &target_dir)?;
            }
        }
        for asset in document.assets.values_mut() {
            asset.path = rebase(&asset.path, source_dir, &target_dir)?;
        }
        // A module's audio asset: a relative path, written as text or as a
        // `{ "path": ... }` object. Package refs and URLs are left alone, as
        // is a development instance's key its development exposes as no
        // asset. When the declarations no longer load, which of an
        // instance's keys name audio is unknown: a save into another
        // directory is refused rather than rebasing one that does not, and a
        // save beside the source keeps every module's paths as authored.
        let developments = match LoadedDevelopments::load(self) {
            Ok(developments) => developments,
            Err(error) if self.modules.iter().any(|module| self.holds_slots(module)) => {
                if absolute_dir(Some(source_dir))? == target_dir {
                    return Ok(document);
                }
                let reason = format!(
                    "cannot save into another directory: a development instance's asset keys \
                     are read as its development declares them, which does not load: {error}"
                );
                return Err(reason.into());
            }
            Err(_) => LoadedDevelopments::default(),
        };
        let declarations = Declarations::of(&developments, None);
        for module in &mut document.modules {
            for value in audio_slots(module, &declarations) {
                let path = match value {
                    serde_json::Value::String(path) => path,
                    serde_json::Value::Object(object) => match object.get_mut("path") {
                        Some(serde_json::Value::String(path)) => path,
                        _ => continue,
                    },
                    _ => continue,
                };
                if is_relative_path(path) {
                    *path = rebase(path, source_dir, &target_dir)?;
                }
            }
        }
        Ok(document)
    }
}

impl Invention {
    /// Whether `module` is an instance of one of this document's
    /// developments with a key an asset may lie under.
    fn holds_slots(&self, module: &crate::invention::ModuleSpec) -> bool {
        let instance = (self.developments.iter()).any(|spec| spec.name == module.module_type);
        instance
            && module_asset_values(&mut module.config.clone())
                .next()
                .is_some()
    }
}

/// A file's directory as an absolute path: the current directory when the
/// file was named without one.
fn absolute_dir(parent: Option<&Path>) -> std::io::Result<PathBuf> {
    match parent {
        Some(parent) if !parent.as_os_str().is_empty() => std::path::absolute(parent),
        _ => std::env::current_dir(),
    }
}

/// Rebases one authored path from `source_dir` to `target_dir`. Absolute
/// paths pass through; a relative path resolves against `source_dir` and
/// comes back relative to `target_dir` when it sits under it, absolute
/// otherwise.
fn rebase(
    authored: &str,
    source_dir: &Path,
    target_dir: &Path,
) -> Result<String, Box<dyn std::error::Error>> {
    let authored_path = PathBuf::from(authored);
    if authored_path.is_absolute() {
        return Ok(authored.to_string());
    }
    let resolved = std::path::absolute(source_dir.join(&authored_path))?;
    let rebased = match resolved.strip_prefix(target_dir) {
        // Relative references in the invention format are portable: always
        // forward slashes, whatever the platform separator.
        Ok(relative) => relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
        Err(_) => resolved.to_string_lossy().into_owned(),
    };
    Ok(rebased)
}

#[cfg(test)]
mod tests {
    use crate::Invention;
    use std::path::PathBuf;

    fn doc_with_refs(source: Option<&str>) -> Invention {
        let mut invention = Invention::from_json(
            r#"{
                "version": "1.0.0",
                "title": "refs",
                "developments": [{ "name": "voice", "path": "voice.json" }],
                "assets": { "score": { "path": "assets/score.json" } },
                "modules": [{ "id": "dac", "type": "dac" }],
                "connections": []
            }"#,
        )
        .unwrap();
        invention.source_path = source.map(PathBuf::from);
        invention
    }

    #[test]
    fn a_save_that_fails_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        // A directory holding a file cannot be replaced by the document.
        let target = dir.path().join("taken.json");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("inside"), "").unwrap();

        doc_with_refs(None).save_to_file(&target).unwrap_err();

        assert!(target.join("inside").exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("piece.json");
        std::fs::write(&target, "{}").unwrap();
        std::fs::set_permissions(&target, PermissionsExt::from_mode(0o600)).unwrap();

        doc_with_refs(None).save_to_file(&target).unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        Invention::from_file(&target.to_string_lossy()).unwrap();
    }

    #[test]
    fn save_into_source_directory_keeps_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("original.json");
        let target = dir.path().join("copy.json");
        let invention = doc_with_refs(Some(&source.to_string_lossy()));

        invention.save_to_file(&target).unwrap();

        let saved = Invention::from_file(&target.to_string_lossy()).unwrap();
        assert_eq!(saved.developments[0].path.as_deref(), Some("voice.json"));
        assert_eq!(saved.assets["score"].path, "assets/score.json");
        assert_eq!(saved.title.as_deref(), Some("refs"));
    }

    #[test]
    fn save_into_other_directory_rebases_to_absolute() {
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let source = source_dir.path().join("original.json");
        let target = target_dir.path().join("copy.json");
        let invention = doc_with_refs(Some(&source.to_string_lossy()));

        invention.save_to_file(&target).unwrap();

        let saved = Invention::from_file(&target.to_string_lossy()).unwrap();
        let dev_path = PathBuf::from(saved.developments[0].path.as_deref().unwrap());
        assert!(dev_path.is_absolute(), "{}", dev_path.display());
        assert!(dev_path.ends_with("voice.json"));
        let asset_path = PathBuf::from(&saved.assets["score"].path);
        assert!(asset_path.is_absolute(), "{}", asset_path.display());
    }

    #[test]
    fn save_into_other_directory_rebases_module_audio_assets() {
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let mut invention = Invention::from_json(
            r#"{
                "version": "1.0.0",
                "modules": [
                    { "id": "p", "type": "sample_player", "config": { "asset": "a.wav" } },
                    { "id": "k", "type": "sample_kit", "config": { "samples": [
                        { "key": 36, "asset": { "path": "kit/b.wav" } },
                        { "key": 38, "asset": "fugue.drums.808@1.2.0:snare.wav" },
                        { "key": 40, "asset": "https://example.com/c.wav" }
                    ] } }
                ],
                "connections": []
            }"#,
        )
        .unwrap();
        invention.source_path = Some(source_dir.path().join("original.json"));
        let target = target_dir.path().join("copy.json");

        invention.save_to_file(&target).unwrap();

        let saved = Invention::from_file(&target.to_string_lossy()).unwrap();
        let source = std::path::absolute(source_dir.path()).unwrap();
        let player = &saved.modules[0].config["asset"];
        assert_eq!(
            player,
            &serde_json::json!(source.join("a.wav").to_string_lossy())
        );
        let samples = &saved.modules[1].config["samples"];
        let kit = source.join("kit").join("b.wav");
        assert_eq!(
            samples[0]["asset"]["path"],
            serde_json::json!(kit.to_string_lossy())
        );
        assert_eq!(samples[1]["asset"], "fugue.drums.808@1.2.0:snare.wav");
        assert_eq!(samples[2]["asset"], "https://example.com/c.wav");
    }

    #[test]
    fn save_without_source_path_writes_paths_as_authored() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("copy.json");
        let invention = doc_with_refs(None);

        invention.save_to_file(&target).unwrap();

        let saved = Invention::from_file(&target.to_string_lossy()).unwrap();
        assert_eq!(saved.developments[0].path.as_deref(), Some("voice.json"));
    }

    #[test]
    fn save_into_a_parent_directory_rebases_to_relative() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("nested").join("original.json");
        let target = dir.path().join("copy.json");
        let invention = doc_with_refs(Some(&source.to_string_lossy()));

        invention.save_to_file(&target).unwrap();

        let saved = Invention::from_file(&target.to_string_lossy()).unwrap();
        let path = saved.developments[0].path.as_deref();
        assert_eq!(path, Some("nested/voice.json"));
        assert_eq!(saved.assets["score"].path, "nested/assets/score.json");
    }

    #[test]
    fn save_into_another_directory_is_refused_when_what_holds_audio_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let mut invention = Invention::from_json(
            r#"{
                "developments": [{ "name": "kit", "path": "missing.json" }],
                "modules": [{ "id": "k", "type": "kit", "config": { "asset": "a.wav" } }],
                "connections": []
            }"#,
        )
        .unwrap();
        invention.source_path = Some(dir.path().join("original.json"));

        let elsewhere = dir.path().join("elsewhere").join("copy.json");
        let error = invention.save_to_file(&elsewhere).unwrap_err().to_string();
        assert!(
            error.contains("cannot save into another directory"),
            "{error}"
        );
        assert!(!elsewhere.exists());

        let beside = dir.path().join("copy.json");
        invention.save_to_file(&beside).unwrap();
        let saved = Invention::from_file(&beside.to_string_lossy()).unwrap();
        assert_eq!(saved.modules[0].config["asset"], "a.wav");
    }

    #[test]
    fn a_file_named_without_a_directory_lies_in_the_current_one() {
        let here = std::env::current_dir().unwrap();
        let bare = std::path::Path::new("piece.json").parent();
        assert_eq!(super::absolute_dir(bare).unwrap(), here);
        assert_eq!(super::absolute_dir(None).unwrap(), here);
    }
}
