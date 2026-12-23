//! Builds the fixture plugin, a WASM component exporting an oscillator.

use std::fs;
use std::path::Path;
use std::process::Command;

/// Builds the fixture into `dir` and returns its path and manifest.
pub fn build(dir: &Path) -> (std::path::PathBuf, fugue::PackageManifest) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = root.join("target/fugue-plugin-fixtures");
    let status = Command::new(env!("CARGO"))
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--manifest-path",
        ])
        .arg(root.join("tests/fixtures/fugue-module-guest/Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target_dir)
        .status()
        .expect("run cargo build for fixture");
    assert!(status.success(), "fixture guest build failed");
    let core_wasm =
        fs::read(target_dir.join("wasm32-unknown-unknown/release/fugue_module_guest.wasm"))
            .expect("read fixture core wasm");
    let component = wit_component::ComponentEncoder::default()
        .module(&core_wasm)
        .expect("read component metadata")
        .validate(true)
        .encode()
        .expect("encode component");
    let path = dir.join("fixture.fugue-module.wasm");
    fs::write(&path, component).expect("write component");
    let manifest = fugue::parse_pkg_str(
        r#"{
          "id": "fugue.test.fixture",
          "version": "1.0.0",
          "kind": "module",
          "license": "MIT",
          "authors": [{ "name": "Fugue Test" }],
          "targets": ["in-graph-agent"],
          "entry": { "wasm": "fixture.fugue-module.wasm" }
        }"#,
    )
    .expect("manifest");
    (path, manifest)
}
