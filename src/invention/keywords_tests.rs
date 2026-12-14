use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use super::{MAX_KEYWORDS, MAX_KEYWORD_CHARS};
use crate::invention::Invention;
use crate::pkg::content::{ContentCatalog, ContentKind, ContentListQuery, ContentRoots};
use crate::rpc::{PackageList, PackageListQuery};
use crate::ModuleRegistry;

fn voice(extra: Value) -> Value {
    let mut document = json!({
        "title": "Voice",
        "modules": [{"id": "osc", "type": "oscillator"}],
        "connections": [],
        "outputs": [{"name": "audio", "from": "osc", "from_port": "audio"}],
    });
    for (key, value) in extra.as_object().unwrap() {
        document[key] = value.clone();
    }
    document
}

fn words(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("word{n}")).collect()
}

fn refusal_of(document: Value) -> String {
    Invention::from_json(&document.to_string())
        .unwrap_err()
        .to_string()
}

#[test]
fn a_document_without_keywords_saves_without_the_key() {
    let saved = Invention::from_json(&voice(json!({})).to_string())
        .unwrap()
        .to_json()
        .unwrap();
    assert!(!saved.contains("keywords"), "{saved}");
    let again = Invention::from_json(&saved).unwrap().to_json().unwrap();
    assert_eq!(again, saved, "the document round-trips byte for byte");
    let empty = Invention::from_json(&voice(json!({"keywords": []})).to_string()).unwrap();
    assert!(!empty.to_json().unwrap().contains("keywords"));
}

#[test]
fn declared_keywords_are_kept_in_order() {
    let declared = ["lighthouse", "sea fog", "Rainy"];
    let document = Invention::from_json(&voice(json!({"keywords": declared})).to_string()).unwrap();
    assert_eq!(document.keywords, declared);
    let saved: Value = serde_json::from_str(&document.to_json().unwrap()).unwrap();
    assert_eq!(saved["keywords"], json!(declared));
}

#[test]
fn more_keywords_than_the_limit_are_refused_naming_it() {
    assert!(
        Invention::from_json(&voice(json!({"keywords": words(MAX_KEYWORDS)})).to_string()).is_ok()
    );
    let error = refusal_of(voice(json!({"keywords": words(MAX_KEYWORDS + 1)})));
    assert!(error.contains("13 declared"), "{error}");
    assert!(error.contains("more than the 12"), "{error}");
}

#[test]
fn an_unreadable_keyword_is_refused_naming_it() {
    let long: String = "é".repeat(MAX_KEYWORD_CHARS);
    assert!(Invention::from_json(&voice(json!({"keywords": [long]})).to_string()).is_ok());
    for (word, why) in [
        (" ", "is blank"),
        (&format!("{long}é")[..], "longer than 32 characters"),
        ("sea\nfog", "control or line-break"),
    ] {
        let error = refusal_of(voice(json!({"keywords": [word]})));
        assert!(error.contains(why), "{word:?}: {error}");
    }
}

#[test]
fn an_inline_development_with_unreadable_keywords_refuses_its_piece() {
    let piece = json!({
        "developments": [{"name": "v", "definition": voice(json!({"keywords": words(13)}))}],
        "modules": [{"id": "voice", "type": "v"}],
        "connections": [],
    });
    assert!(refusal_of(piece).contains("more than the 12"));
}

#[test]
fn keywords_build_nothing() {
    let plain = Invention::from_json(&voice(json!({})).to_string()).unwrap();
    let declared =
        Invention::from_json(&voice(json!({"keywords": ["lighthouse"]})).to_string()).unwrap();
    assert_eq!(plain.as_built(), declared.as_built());
}

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn manifest(id: &str, kind: &str, entry: Value, extra: Value) -> Value {
    let mut manifest = json!({
        "id": id, "version": "1.0.0", "kind": kind, "license": "MIT",
        "authors": [{"name": "Test"}], "targets": ["external-agent"], "entry": entry,
    });
    for (key, value) in extra.as_object().unwrap() {
        manifest[key] = value.clone();
    }
    manifest
}

#[test]
fn a_catalog_entry_carries_its_documents_keywords() {
    let temp = tempfile::tempdir().unwrap();
    let roots = ContentRoots {
        packages: temp.path().join("packs"),
        workspace: temp.path().join("inventions"),
    };
    for (id, extra) in [
        (
            "fugue.test.lighthouse",
            json!({"keywords": ["lighthouse", "fog"]}),
        ),
        ("fugue.test.plain", json!({})),
    ] {
        let root = roots.packages.join(id).join("1.0.0");
        let entry = json!({"development": "voice.json"});
        write(
            &root.join("fugue.pkg.json"),
            &manifest(id, "development", entry, json!({})),
        );
        write(&root.join("voice.json"), &voice(extra));
    }
    write(
        &roots.workspace.join("harbor.json"),
        &json!({"keywords": ["harbor"], "modules": [], "connections": []}),
    );
    let page = ContentCatalog::new(roots, "session")
        .list(&ContentListQuery::default())
        .unwrap();
    let keywords_of = |id: &str| {
        let item = page.items.iter().find(|item| item.id == id).unwrap();
        (item.keywords.clone(), serde_json::to_value(item).unwrap())
    };
    let (declared, listed) = keywords_of("fugue.test.lighthouse");
    assert_eq!(declared, ["lighthouse", "fog"]);
    assert_eq!(listed["keywords"], json!(["lighthouse", "fog"]));
    let (none, listed) = keywords_of("fugue.test.plain");
    assert!(none.is_empty());
    assert!(listed.get("keywords").is_none(), "{listed}");
    let (workspace, _) = keywords_of("workspace:harbor.json");
    assert_eq!(workspace, ["harbor"]);
    let harbor = page
        .items
        .iter()
        .find(|item| item.id == "workspace:harbor.json");
    assert_eq!(harbor.unwrap().kind, ContentKind::Invention);
}

#[test]
fn a_package_entry_carries_its_manifests_keywords() {
    let temp = tempfile::tempdir().unwrap();
    let packages = temp.path();
    let skill = packages.join("fugue.test.skill/1.0.0");
    let entry = json!({"skill": "SKILL.md"});
    let extra = json!({"keywords": ["lighthouse"]});
    write(
        &skill.join("fugue.pkg.json"),
        &manifest("fugue.test.skill", "skill", entry, extra),
    );
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: s\ndescription: A skill.\n---\n# S\n",
    )
    .unwrap();
    let query = PackageListQuery::default();
    let list = PackageList::local(&ModuleRegistry::default(), packages, &query).unwrap();
    let listed = serde_json::to_value(&list).unwrap();
    let skill = (listed["packages"].as_array().unwrap().iter())
        .find(|package| package["id"] == "fugue.test.skill")
        .unwrap();
    assert_eq!(skill["keywords"], json!(["lighthouse"]));
    let builtin = (listed["packages"].as_array().unwrap().iter())
        .find(|package| package["id"] == "builtin")
        .unwrap();
    assert!(builtin.get("keywords").is_none(), "{builtin}");
}

#[test]
fn a_manifest_declares_readable_keywords_and_only_where_no_document_does() {
    let skill = |keywords: Value| {
        let entry = json!({"skill": "SKILL.md"});
        let manifest = manifest(
            "fugue.test.skill",
            "skill",
            entry,
            json!({"keywords": keywords}),
        );
        crate::pkg::parse_str(&manifest.to_string())
    };
    assert_eq!(
        skill(json!(["lighthouse"])).unwrap().keywords,
        ["lighthouse"]
    );
    let error = skill(json!(words(13))).unwrap_err().to_string();
    assert!(error.contains("more than the 12"), "{error}");
    let entry = json!({"development": "voice.json"});
    let development = manifest(
        "fugue.test.voice",
        "development",
        entry,
        json!({"keywords": ["x"]}),
    );
    let error = crate::pkg::parse_str(&development.to_string())
        .unwrap_err()
        .to_string();
    assert!(error.contains("entry document"), "{error}");
}

/// Installs a development package `id` whose document declares `extra`.
fn development_package(packages: &Path, id: &str, extra: Value) {
    let root = packages.join(id).join("1.0.0");
    let entry = json!({"development": "voice.json"});
    write(
        &root.join("fugue.pkg.json"),
        &manifest(id, "development", entry, json!({})),
    );
    write(&root.join("voice.json"), &voice(extra));
}

#[test]
fn a_development_packages_entry_carries_its_documents_keywords() {
    let temp = tempfile::tempdir().unwrap();
    let packages = temp.path().join("packs");
    let lighthouse = json!({"keywords": ["lighthouse", "fog"]});
    development_package(&packages, "fugue.test.lighthouse", lighthouse);
    development_package(&packages, "fugue.test.plain", json!({}));
    let roots = ContentRoots {
        packages: packages.clone(),
        workspace: temp.path().join("inventions"),
    };
    let content = ContentCatalog::new(roots, "session")
        .list(&ContentListQuery::default())
        .unwrap();
    for detail in [false, true] {
        let query = PackageListQuery {
            detail,
            ..PackageListQuery::default()
        };
        let list = PackageList::local(&ModuleRegistry::default(), &packages, &query).unwrap();
        assert!(list.diagnostics.is_empty(), "{:?}", list.diagnostics);
        let listed = serde_json::to_value(&list).unwrap();
        let package = |id: &str| {
            (listed["packages"].as_array().unwrap().iter())
                .find(|package| package["id"] == id)
                .unwrap()
                .clone()
        };
        let entry = content
            .items
            .iter()
            .find(|item| item.id == "fugue.test.lighthouse");
        assert_eq!(
            package("fugue.test.lighthouse")["keywords"],
            json!(entry.unwrap().keywords),
        );
        let plain = package("fugue.test.plain");
        assert!(plain.get("keywords").is_none(), "{plain}");
    }
    let one = crate::rpc::PackageInfo::installed(&packages, "fugue.test.lighthouse", "1.0.0");
    assert_eq!(one.unwrap().keywords, ["lighthouse", "fog"]);
}

#[test]
fn a_development_package_whose_keywords_cannot_be_read_is_a_diagnostic() {
    let temp = tempfile::tempdir().unwrap();
    let packages = temp.path();
    let too_many = json!({"keywords": words(MAX_KEYWORDS + 1)});
    development_package(packages, "fugue.test.wordy", too_many);
    let query = PackageListQuery::default();
    let list = PackageList::local(&ModuleRegistry::default(), packages, &query).unwrap();
    assert!(list.packages.iter().all(|p| p.id != "fugue.test.wordy"));
    let [diagnostic] = list.diagnostics.as_slice() else {
        panic!("{:?}", list.diagnostics)
    };
    assert!(
        diagnostic.message.contains("fugue.test.wordy@1.0.0")
            && diagnostic.message.contains("more than the 12"),
        "{}",
        diagnostic.message
    );
}
