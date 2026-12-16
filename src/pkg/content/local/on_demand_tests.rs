//! A host may name packages it makes available on demand: content whose
//! only missing dependencies are among them is listed and described as if
//! they were installed, while loading it still needs them installed.

use super::*;
use serde_json::json;

const GRAND: &str = "fugue.test.grand";

fn roots() -> (tempfile::TempDir, ContentRoots) {
    let temp = tempfile::tempdir().unwrap();
    let roots = ContentRoots {
        packages: temp.path().join("packs"),
        workspace: temp.path().join("inventions"),
    };
    (temp, roots)
}

fn write(path: &Path, value: serde_json::Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

/// `id`@1.0.0 of `kind`, its entry `document`, depending on `deps`.
fn package(roots: &ContentRoots, id: &str, kind: &str, deps: &[&str], document: serde_json::Value) {
    let root = roots.packages.join(id).join("1.0.0");
    let (key, file) = match kind {
        "development" => ("development", "voice.json"),
        _ => ("invention", "example.json"),
    };
    write(
        &root.join("fugue.pkg.json"),
        json!({"id": id, "version": "1.0.0", "kind": kind, "license": "MIT",
            "authors": [{"name": "Test"}], "targets": ["external-agent"], "deps": deps,
            "entry": {key: file}}),
    );
    write(&root.join(file), document);
}

/// A sampled instrument playing the grand's recording, and a piece playing
/// it; the grand itself is not installed.
fn keys_and_piece(roots: &ContentRoots) -> (ContentRef, ContentRef) {
    let zone = json!({"root_note": 60, "asset": format!("{GRAND}@=1.0.0:samples/c4.wav")});
    package(
        roots,
        "fugue.test.keys",
        "development",
        &["fugue.test.grand@=1.0.0"],
        json!({"modules": [{"id": "keys", "type": "sample_instrument", "config": {"zones": [zone]}}],
            "connections": [], "outputs": [{"name": "audio", "from": "keys", "from_port": "audio_left"}]}),
    );
    let keys = ContentRef::Package {
        package: "fugue.test.keys".into(),
        version: "1.0.0".into(),
    };
    package(
        roots,
        "fugue.test.piece",
        "invention",
        &["fugue.test.keys@=1.0.0"],
        json!({"developments": [{"name": "keys", "ref": keys}],
            "modules": [{"id": "voice", "type": "keys"}, {"id": "out", "type": "dac"}],
            "connections": [{"from": "voice", "from_port": "audio", "to": "out", "to_port": "audio"}]}),
    );
    let piece = ContentRef::Package {
        package: "fugue.test.piece".into(),
        version: "1.0.0".into(),
    };
    (keys, piece)
}

fn listed(catalog: &mut ContentCatalog) -> (Vec<String>, Vec<String>) {
    let page = catalog.list(&ContentListQuery::default()).unwrap();
    let items = page.items.iter().map(|item| item.id.clone()).collect();
    let codes = page.diagnostics.iter().map(|d| d.message.clone()).collect();
    (items, codes)
}

fn detail(reference: &ContentRef) -> ContentDetailQuery {
    ContentDetailQuery {
        schema_version: 1,
        reference: reference.clone(),
    }
}

#[test]
fn content_missing_only_a_package_available_on_demand_is_listed_and_described() {
    let (_temp, roots) = roots();
    let (keys, piece) = keys_and_piece(&roots);
    let mut catalog = ContentCatalog::new(roots, "session");
    let (items, diagnostics) = listed(&mut catalog);
    assert!(items.is_empty(), "{items:?}");
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");

    catalog.set_on_demand([(GRAND.to_string(), "1.0.0".to_string())]);
    let (items, diagnostics) = listed(&mut catalog);
    assert_eq!(items, ["fugue.test.keys", "fugue.test.piece"]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let described = catalog.detail(&detail(&keys)).unwrap();
    assert!(described.interface.is_some());
    assert_eq!(
        catalog.detail(&detail(&piece)).unwrap().dependencies,
        [keys]
    );
}

#[test]
fn any_other_missing_dependency_is_a_diagnostic_as_before() {
    let (_temp, roots) = roots();
    keys_and_piece(&roots);
    let mut catalog = ContentCatalog::new(roots, "session");
    // Another version, and another package, are not what the content needs.
    catalog.set_on_demand([
        (GRAND.to_string(), "2.0.0".to_string()),
        ("fugue.test.upright".to_string(), "1.0.0".to_string()),
    ]);
    let (items, diagnostics) = listed(&mut catalog);
    assert!(items.is_empty(), "{items:?}");
    assert!(
        diagnostics.iter().all(|d| d.contains(GRAND)),
        "{diagnostics:?}"
    );
}

#[test]
fn loading_still_needs_the_package_installed() {
    let (_temp, roots) = roots();
    let (_, piece) = keys_and_piece(&roots);
    let mut catalog = ContentCatalog::new(roots.clone(), "session");
    catalog.set_on_demand([(GRAND.to_string(), "1.0.0".to_string())]);
    let refused = catalog.load_invention(&detail(&piece)).unwrap_err();
    assert_eq!(refused.code, "dependency_not_found");

    // Once the host installs it, the piece loads.
    let grand = roots.packages.join(GRAND).join("1.0.0");
    write(
        &grand.join("fugue.pkg.json"),
        json!({"id": GRAND, "version": "1.0.0", "kind": "sample-pack", "license": "MIT",
            "authors": [{"name": "Test"}], "targets": ["external-agent"],
            "entry": {"samples": "samples.json"}}),
    );
    write(
        &grand.join("samples.json"),
        json!({"license": "MIT", "sample_rate": [48000], "files": [{"path": "samples/c4.wav"}]}),
    );
    fs::create_dir_all(grand.join("samples")).unwrap();
    fs::write(grand.join("samples/c4.wav"), b"RIFF").unwrap();
    catalog.load_invention(&detail(&piece)).unwrap();
}

#[test]
fn an_installed_package_missing_a_recording_keeps_its_diagnostic() {
    let (_temp, roots) = roots();
    keys_and_piece(&roots);
    // The grand is installed, but without the recording the keys play.
    let grand = roots.packages.join(GRAND).join("1.0.0");
    write(
        &grand.join("fugue.pkg.json"),
        json!({"id": GRAND, "version": "1.0.0", "kind": "sample-pack", "license": "MIT",
            "authors": [{"name": "Test"}], "targets": ["external-agent"],
            "entry": {"samples": "samples.json"}}),
    );
    write(
        &grand.join("samples.json"),
        json!({"license": "MIT", "sample_rate": [48000], "files": []}),
    );
    let mut catalog = ContentCatalog::new(roots, "session");
    catalog.set_on_demand([(GRAND.to_string(), "1.0.0".to_string())]);
    let (items, diagnostics) = listed(&mut catalog);
    assert!(!items.contains(&"fugue.test.keys".to_string()), "{items:?}");
    assert!(!diagnostics.is_empty());
}
