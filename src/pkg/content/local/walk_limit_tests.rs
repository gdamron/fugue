//! How deep and how wide a document's imports may go.

use super::test_support::{roots, write_json};
use super::*;
use serde_json::json;

fn importing(developments: Vec<serde_json::Value>) -> serde_json::Value {
    json!({"developments": developments, "connections": [],
        "modules": [{"id": "lead", "type": "oscillator"}],
        "outputs": [{"name": "audio", "from": "lead", "from_port": "audio"}]})
}

/// Why `entry.json` cannot be read, or `None` when it can.
fn refusal(roots: &ContentRoots, entry: &serde_json::Value) -> Option<String> {
    write_json(&roots.workspace.join("entry.json"), entry);
    let reference = ContentRef::Workspace {
        workspace_path: "entry.json".into(),
        revision: String::new(),
    };
    let error = (roots.inspect(&reference, Hashing::Full, Purpose::Browse)).err()?;
    assert_eq!(error.code, "invalid_content");
    Some(error.message)
}

/// Files that import one another, the first of them `level1.json`, `files`
/// deep under the entry, the last holding `last`.
fn write_chain(roots: &ContentRoots, files: usize, last: &serde_json::Value) {
    let path = |level: usize| format!("level{level}.json");
    for level in 1..files {
        let next = importing(vec![json!({"name": "next", "path": path(level + 1)})]);
        write_json(&roots.workspace.join(path(level)), &next);
    }
    write_json(&roots.workspace.join(path(files)), last);
}

#[test]
fn files_import_one_another_64_levels_deep_and_no_deeper() {
    let (_temp, roots) = roots();
    let entry = importing(vec![json!({"name": "next", "path": "level1.json"})]);
    write_chain(&roots, 64, &importing(vec![]));
    assert_eq!(refusal(&roots, &entry), None);
    write_chain(&roots, 65, &importing(vec![]));
    let refused = refusal(&roots, &entry).unwrap();
    assert!(refused.contains("exceeds 64 levels"), "{refused}");
}

/// The JSON parser stops short of 64 levels in one file, so files carry the
/// first 40.
#[test]
fn inline_developments_count_toward_the_64_levels() {
    let (_temp, roots) = roots();
    let entry = importing(vec![json!({"name": "next", "path": "level1.json"})]);
    let nested = |levels: usize| {
        (0..levels).fold(importing(vec![]), |inner, _| {
            importing(vec![json!({"name": "next", "definition": inner})])
        })
    };
    write_chain(&roots, 40, &nested(24));
    assert_eq!(refusal(&roots, &entry), None);
    write_chain(&roots, 40, &nested(25));
    let refused = refusal(&roots, &entry).unwrap();
    assert!(refused.contains("nesting exceeds 64 levels"), "{refused}");
}

#[test]
fn a_document_reads_10000_files_and_no_more() {
    let (_temp, roots) = roots();
    write_json(&roots.workspace.join("part.json"), &importing(vec![]));
    let parts = |count: usize| {
        let part = |n| json!({"name": format!("part{n}"), "path": "part.json"});
        importing((0..count).map(part).collect())
    };
    // The entry is one of them.
    assert_eq!(refusal(&roots, &parts(9_999)), None);
    let refused = refusal(&roots, &parts(10_000)).unwrap();
    assert!(refused.contains("10000 files"), "{refused}");
}
