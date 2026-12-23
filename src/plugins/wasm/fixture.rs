//! The guest module the tests load (the one `tests/plugin_wit_test.rs` does),
//! built once for the process.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Where the fixture and what it compiles to are kept between runs.
pub(super) fn target_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target/fugue-plugin-fixtures")
}

/// The fixture's package manifest, beside its built component.
pub(crate) fn manifest_path() -> &'static Path {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let dir = target_dir().join("package");
        fs::create_dir_all(&dir).expect("create the package");
        // In one step each, as another test process may be reading them.
        let write = |name: &str, bytes: &[u8]| {
            super::cache::write_whole(&dir.join(name), bytes).expect("write the package")
        };
        write("fixture.fugue-module.wasm", &component());
        let manifest = serde_json::json!({
            "id": "fugue.test.fixture", "version": "1.0.0", "kind": "module",
            "license": "MIT", "authors": [{ "name": "Fugue Test" }],
            "targets": ["in-graph-agent"], "entry": { "wasm": "fixture.fugue-module.wasm" }
        });
        write("fugue-module.json", manifest.to_string().as_bytes());
        dir.join("fugue-module.json")
    })
}

/// The fixture's component.
pub(crate) fn component_path() -> PathBuf {
    manifest_path().with_file_name("fixture.fugue-module.wasm")
}

pub(crate) fn manifest() -> crate::pkg::PackageManifest {
    crate::pkg::parse_path(manifest_path()).expect("manifest")
}

fn component() -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = target_dir();
    let status = Command::new(env!("CARGO"))
        .args([
            "build",
            "--manifest-path",
            "tests/fixtures/fugue-module-guest/Cargo.toml",
            "--target",
            "wasm32-unknown-unknown",
            "--release",
        ])
        .current_dir(root)
        .env("CARGO_TARGET_DIR", &target_dir)
        .status()
        .expect("run cargo build for fixture");
    assert!(status.success(), "fixture guest build failed");
    let core = target_dir.join("wasm32-unknown-unknown/release/fugue_module_guest.wasm");
    wit_component::ComponentEncoder::default()
        .module(&fs::read(core).expect("read fixture core wasm"))
        .expect("read component metadata")
        .validate(true)
        .encode()
        .expect("encode component")
}
