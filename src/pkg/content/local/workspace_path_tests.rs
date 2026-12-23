//! A workspace document is named by `/` whatever the system's separator is.

use super::test_support::{roots, write_json};
use super::*;
use serde_json::json;

fn document(developments: serde_json::Value, kind: &str) -> serde_json::Value {
    json!({"developments": developments, "modules": [{"id": "lead", "type": kind}],
        "connections": [], "outputs": [{"name": "audio", "from": "lead", "from_port": "audio"}]})
}

#[test]
fn a_document_in_a_subfolder_is_listed_opened_and_imported() {
    let (_temp, roots) = roots();
    write_json(
        &roots.workspace.join("lib/voices/pad.json"),
        &document(json!([]), "oscillator"),
    );
    write_json(
        &roots.workspace.join("lib/duo.json"),
        &document(json!([{"name": "pad", "path": "voices/pad.json"}]), "pad"),
    );
    let mut catalog = ContentCatalog::new(roots.clone(), "session");
    let page = catalog.list(&ContentListQuery::default()).unwrap();
    assert!(page.diagnostics.is_empty(), "{:?}", page.diagnostics);
    let named = |wanted: &str| {
        let named = |reference: &&ContentRef| matches!(reference, ContentRef::Workspace { workspace_path, .. } if workspace_path == wanted);
        let references = page.items.iter().map(|entry| &entry.reference);
        references
            .clone()
            .find(named)
            .cloned()
            .unwrap_or_else(|| panic!("no {wanted} in {:?}", references.collect::<Vec<_>>()))
    };
    let (pad, duo) = (named("lib/voices/pad.json"), named("lib/duo.json"));

    let query = ContentDetailQuery {
        schema_version: 1,
        reference: duo.clone(),
    };
    let detail = catalog.detail(&query).unwrap();
    assert_eq!(detail.dependencies, std::slice::from_ref(&pad));
    for reference in [&pad, &duo] {
        roots.load_development(reference).unwrap();
        let importing = document(json!([{"name": "part", "ref": reference}]), "part");
        write_json(&roots.workspace.join("sets/one.json"), &importing);
        let one = ContentRef::Workspace {
            workspace_path: "sets/one.json".into(),
            revision: String::new(),
        };
        let resolved = roots.inspect(&one, Hashing::Full, Purpose::Browse).unwrap();
        roots.load_development(&resolved.entry.reference).unwrap();
    }
}

#[test]
fn a_path_is_named_from_its_root_by_parts() {
    let root = Path::new("root");
    let path: PathBuf = ["root", "lib", "voices", "pad.json"].iter().collect();
    assert_eq!(path_under(root, &path).unwrap(), "lib/voices/pad.json");
    let outside = path_under(root, Path::new("other/pad.json")).unwrap_err();
    assert_eq!(outside.code, "outside_root");
}

#[cfg(unix)]
#[test]
fn a_path_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let path = Path::new("root").join(std::ffi::OsStr::from_bytes(b"pad\xff.json"));
    let error = path_under(Path::new("root"), &path).unwrap_err();
    assert_eq!(error.code, "invalid_content");
}
