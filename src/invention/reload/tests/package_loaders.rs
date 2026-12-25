//! Which module types a reload under another lockfile rebuilds for the
//! package content they hold.

use std::fs;
use std::path::Path;

use crate::invention::reload::governed::loads_in_development;

/// Whether code under `path`, tests and comments left out, reaches the
/// sample loader.
fn loads_samples(path: &Path) -> bool {
    let name = path.file_name().unwrap().to_string_lossy();
    if path.is_dir() {
        let mut entries = fs::read_dir(path).unwrap();
        return name != "tests" && entries.any(|entry| loads_samples(&entry.unwrap().path()));
    }
    name.ends_with(".rs")
        && !name.ends_with("tests.rs")
        && fs::read_to_string(path)
            .unwrap()
            .lines()
            .any(|line| line.contains("sample_loading::") && !line.trim_start().starts_with("//"))
}

/// A type left out would keep playing content the new lockfile never
/// verified. Read from the source, so a new module is covered as it is added.
#[test]
fn every_module_that_loads_samples_counts_as_holding_package_content() {
    let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/modules");
    let mut loaders = Vec::new();
    for entry in fs::read_dir(modules).unwrap() {
        let path = entry.unwrap().path();
        let module_type = path.file_stem().unwrap().to_string_lossy().into_owned();
        if ["mod", "sample_loading"].contains(&module_type.as_str()) || !loads_samples(&path) {
            continue;
        }
        assert!(
            loads_in_development(&module_type),
            "'{module_type}' uses `sample_loading`: name it in `PACKAGE_LOADERS`"
        );
        loaders.push(module_type);
    }
    loaders.sort();
    let known = [
        "sample_instrument",
        "sample_kit",
        "sample_player",
        "sample_slicer",
    ];
    assert_eq!(loaders, known, "the scan finds the modules known to load");
}
