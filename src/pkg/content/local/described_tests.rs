//! A development's detail lists what each control it exposes is, as a
//! module's description lists its controls, without loading it.

use super::*;
use crate::{ControlKind, ControlValue};
use serde_json::json;

fn described(document: &serde_json::Value) -> Vec<crate::ControlMeta> {
    described_beside(document, &[], &[])
}

/// What the development `document` describes, with `files` beside it and
/// the development `packages` installed (each `(id, document)`, version
/// 1.0.0), which it depends on.
fn described_beside(
    document: &serde_json::Value,
    files: &[(&str, serde_json::Value)],
    packages: &[(&str, serde_json::Value)],
) -> Vec<crate::ControlMeta> {
    let temp = tempfile::tempdir().unwrap();
    let roots = ContentRoots {
        packages: temp.path().join("packs"),
        workspace: temp.path().join("inventions"),
    };
    let install = |id: &str, document: &serde_json::Value, deps: Vec<String>| {
        let root = roots.packages.join(id).join("1.0.0");
        fs::create_dir_all(&root).unwrap();
        let manifest = json!({"id":id,"version":"1.0.0","kind":"development","license":"MIT",
            "authors":[{"name":"Test"}],"targets":["external-agent"],"deps":deps,
            "entry":{"development":"voice.json"}});
        fs::write(root.join("fugue.pkg.json"), manifest.to_string()).unwrap();
        fs::write(root.join("voice.json"), document.to_string()).unwrap();
        root
    };
    for (id, document) in packages {
        install(id, document, Vec::new());
    }
    let deps = (packages.iter())
        .map(|(id, _)| format!("{id}@=1.0.0"))
        .collect();
    let id = "fugue.test.voice";
    let root = install(id, document, deps);
    for (name, file) in files {
        fs::write(root.join(name), file.to_string()).unwrap();
    }
    let reference = ContentRef::Package {
        package: id.into(),
        version: "1.0.0".into(),
    };
    let query = ContentDetailQuery {
        schema_version: 1,
        reference,
    };
    let detail = ContentCatalog::new(roots, "session")
        .detail(&query)
        .unwrap();
    let wire = serde_json::to_value(&detail).unwrap();
    assert_eq!(
        wire["controls"].as_array().map(Vec::len),
        Some(detail.controls.len())
    );
    detail.controls
}

fn range(meta: &crate::ControlMeta) -> (f32, f32, Option<String>) {
    match &meta.kind {
        ControlKind::Number { min, max, hints } => (*min, *max, hints.unit.clone()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_pad_lists_warmth_with_a_description_a_default_and_a_range_in_hz() {
    let pad: serde_json::Value =
        serde_json::from_str(include_str!("../../../../examples/developments/pad.json")).unwrap();
    let controls = described(&pad);
    let keys: Vec<_> = controls.iter().map(|meta| meta.key.as_str()).collect();
    assert_eq!(keys, ["attack", "release", "warmth", "motion"]);
    let warmth = &controls[2];
    assert!(!warmth.description.is_empty());
    assert!(matches!(warmth.default, ControlValue::Number(_)));
    let (min, max, unit) = range(warmth);
    assert!(min < max && max <= 20_000.0, "{min}..{max}");
    assert_eq!(unit.as_deref(), Some("Hz"));
}

#[test]
fn a_declared_range_narrows_and_a_fanned_out_name_lists_its_first_target() {
    let voice = json!({
        "modules": [
            {"id": "osc", "type": "oscillator"},
            {"id": "lp", "type": "filter", "config": {"cutoff": 900}},
            {"id": "hp", "type": "filter", "config": {"cutoff": 100}}
        ],
        "connections": [],
        "outputs": [{"name": "audio", "from": "osc", "from_port": "audio"}],
        "controls": [
            {"name": "brightness", "module": "lp", "control": "cutoff",
             "range": {"min": 200, "max": 4000}, "description": "How bright it sounds"},
            {"name": "brightness", "module": "hp", "control": "cutoff"},
            {"name": "pitch", "module": "osc", "control": "frequency"}
        ]
    });
    let controls = described(&voice);
    assert_eq!(controls.len(), 2);
    let brightness = &controls[0];
    assert_eq!(brightness.key, "brightness");
    assert_eq!(brightness.description, "How bright it sounds");
    assert_eq!(brightness.default, ControlValue::Number(900.0));
    assert_eq!(range(brightness), (200.0, 4000.0, Some("Hz".into())));
    assert_eq!(controls[1].key, "pitch");
}

#[test]
fn a_control_in_a_nested_development_lists_what_that_development_lists() {
    let inner = json!({
        "modules": [{"id": "lp", "type": "filter"}],
        "connections": [],
        "controls": [{"name": "tone", "module": "lp", "control": "cutoff",
                      "range": {"min": 300, "max": 3000}}]
    });
    let outer = json!({
        "developments": [{"name": "body", "definition": inner}],
        "modules": [{"id": "b", "type": "body", "config": {"tone": 1200}}],
        "connections": [],
        "controls": [{"name": "tone", "module": "b", "control": "tone"}]
    });
    let controls = described(&outer);
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].default, ControlValue::Number(1200.0));
    assert_eq!(range(&controls[0]), (300.0, 3000.0, Some("Hz".into())));
}

/// A nested development read from a file or another package lists what it
/// lists inline, and a start outside its range is held in it, as the build
/// holds it.
#[test]
fn a_development_nested_by_path_or_ref_lists_its_controls_held_in_range() {
    let inner = json!({
        "modules": [{"id": "lp", "type": "filter"}],
        "connections": [],
        "controls": [{"name": "tone", "module": "lp", "control": "cutoff",
                      "range": {"min": 300, "max": 3000}}]
    });
    let outer = |development: serde_json::Value| {
        json!({
            "developments": [development],
            "modules": [{"id": "b", "type": "body", "config": {"tone": 5000}}],
            "connections": [],
            "controls": [{"name": "tone", "module": "b", "control": "tone"}]
        })
    };
    let by_path = outer(json!({"name": "body", "path": "body.json"}));
    let controls = described_beside(&by_path, &[("body.json", inner.clone())], &[]);
    let by_ref = outer(json!({"name": "body",
        "ref": {"package": "fugue.test.body", "version": "1.0.0"}}));
    let by_ref = described_beside(&by_ref, &[], &[("fugue.test.body", inner)]);
    for controls in [controls, by_ref] {
        assert_eq!(controls.len(), 1);
        assert_eq!(controls[0].default, ControlValue::Number(3000.0));
        assert_eq!(range(&controls[0]), (300.0, 3000.0, Some("Hz".into())));
    }
}
