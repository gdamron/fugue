//! A refusal of a document names the field it is about.

use super::Invention;

/// The refusal of `document`, a valid document with one field changed.
fn refusal(document: serde_json::Value) -> String {
    Invention::from_json(&document.to_string())
        .unwrap_err()
        .to_string()
}

fn document() -> serde_json::Value {
    serde_json::json!({
        "version": "1.0.0",
        "modules": [{"id": "osc", "type": "oscillator"}, {"id": "out", "type": "dac"}],
        "connections": [{"from": "osc", "from_port": "audio", "to": "out", "to_port": "audio"}]
    })
}

#[test]
fn a_numeric_version_is_refused_by_name_with_a_version_it_takes() {
    let mut document = document();
    document["version"] = 1.into();
    let refused = refusal(document);
    assert!(refused.starts_with("version: "), "{refused}");
    assert!(refused.contains("\"1.0.0\""), "{refused}");
    assert!(Invention::from_json(&self::document().to_string()).is_ok());
}

#[test]
fn a_wrong_type_deep_in_a_document_names_its_path() {
    let mut id = document();
    id["modules"][0]["id"] = 5.into();
    let refused = refusal(id);
    assert!(refused.contains("modules[0].id"), "{refused}");

    let mut from = document();
    from["connections"][0]["from"] = 3.into();
    let refused = refusal(from);
    assert!(refused.contains("connections[0].from"), "{refused}");
}

#[test]
fn a_refusal_of_the_whole_document_names_no_path() {
    let refused = Invention::from_json("[]").unwrap_err().to_string();
    assert!(!refused.starts_with('.'), "{refused}");
    assert!(Invention::from_json("not json").is_err());
}

#[test]
fn only_whitespace_may_follow_the_document() {
    let text = self::document().to_string();
    assert!(Invention::from_json(&format!("{text} \n")).is_ok());
    for after in [" garbage", "{}", &text] {
        let refused = Invention::from_json(&format!("{text}{after}"));
        assert!(refused.is_err(), "{after}");
    }
}
