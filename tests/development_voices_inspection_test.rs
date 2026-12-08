//! A development instance playing several voices is inspected as the one
//! instance it is: its count shown beside its id and type, and no module
//! the voices are built from named.

mod development_voices_support;

use development_voices_support::*;
use fugue::rpc::inspect_document;
use serde_json::{json, Value};

fn inspected(document: &Value, selection: Value) -> String {
    let query = json!({ "selection": selection }).to_string();
    let revision = r#"{"session_id":"test","revision":1}"#;
    inspect_document(&document.to_string(), revision, &query, None).unwrap()
}

#[test]
fn inspection_shows_one_instance_with_its_count() {
    let document = written(8, json!({ "warmth": 1200 }), &[]);
    let overview = inspected(&document, json!({ "kind": "overview" }));
    assert!(
        overview.contains(r#"{"id":"pad","type":"pad","voice_count":8}"#),
        "{overview}"
    );
    // A builtin's own count is shown as before: by its config alone.
    let divisi = json!({ "modules": [
        { "id": "div", "type": "divisi", "config": { "voice_count": 4 } }
    ], "connections": [] });
    let plain = inspected(&divisi, json!({ "kind": "overview" }));
    assert!(plain.contains(r#"{"id":"div","type":"divisi"}"#), "{plain}");
    for selection in [
        json!({ "kind": "module", "id": "pad" }),
        json!({ "kind": "development", "name": "pad" }),
        json!({ "kind": "value", "pointer": "/modules" }),
    ] {
        let page = inspected(&document, selection);
        assert!(page.contains("voice_count"), "{page}");
        assert!(!names_generated(&page), "{page}");
    }
}
