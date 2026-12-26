use serde_json::{json, Value};

use super::*;
use crate::rpc::StructuralEdit;
use crate::{InventionBuilder, NullBackend, RenderEngine};

/// A piece listing the oscillator's frequency, labeled, and the mixer's
/// master, unlabeled.
fn piece(shown: Value) -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator" },
            { "id": "mix", "type": "mixer", "config": { "levels": [0.5] } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "mix", "to_port": "audio.0" },
            { "from": "mix", "from_port": "audio_left", "to": "dac", "to_port": "audio_left" }
        ],
        "shown_controls": shown
    })
}

fn listed() -> Value {
    json!([
        { "module": "osc", "control": "frequency", "label": "Brightness" },
        { "module": "mix", "control": "master" }
    ])
}

fn invention(document: &Value) -> Invention {
    Invention::from_json(&document.to_string()).unwrap()
}

fn build_error(document: &Value) -> String {
    match InventionBuilder::new(48_000).build(invention(document)) {
        Ok(_) => panic!("built: {document}"),
        Err(error) => error.to_string(),
    }
}

fn label(listing: &[(String, Vec<ControlMeta>)], id: &str, key: &str) -> Option<String> {
    let (_, controls) = listing.iter().find(|(module, _)| module == id).unwrap();
    let meta = controls.iter().find(|meta| meta.key == key).unwrap();
    meta.label.clone()
}

#[test]
fn a_list_loads_and_saves_as_written_and_a_document_without_one_saves_without_it() {
    let document = invention(&piece(listed()));
    assert_eq!(document.shown_controls.len(), 2);
    assert_eq!(document.shown_label("osc", "frequency"), Some("Brightness"));
    assert_eq!(document.shown_label("mix", "master"), None);
    let saved = document.to_json().unwrap();
    assert_eq!(saved.matches("\"label\"").count(), 1, "{saved}");
    assert_eq!(Invention::from_json(&saved).unwrap(), document);

    let mut plain = piece(json!([]));
    plain.as_object_mut().unwrap().remove("shown_controls");
    let saved = invention(&plain).to_json().unwrap();
    assert!(!saved.contains("shown_controls"), "{saved}");
    let empty = invention(&piece(json!([]))).to_json().unwrap();
    assert!(!empty.contains("shown_controls"), "{empty}");
}

#[test]
fn a_list_is_not_part_of_what_a_document_builds_and_raises_no_minimum_core() {
    let listed = invention(&piece(listed()));
    let plain = invention(&piece(json!([])));
    assert_ne!(listed, plain);
    assert_eq!(listed.as_built(), plain.as_built());
    assert_eq!(listed.features_minimum_core(), None);
}

#[test]
fn a_listed_control_reads_by_its_label_and_the_others_as_before() {
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&piece(listed())))
        .unwrap();
    let running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    let all = running.list_all_controls();
    assert_eq!(
        label(&all, "osc", "frequency").as_deref(),
        Some("Brightness")
    );
    assert_eq!(label(&all, "mix", "master"), None, "listed with no label");
    assert_eq!(label(&all, "mix", "level.0"), None, "not listed");
    // A daemon's snapshot, which its list_controls reads, labels them too.
    let snapshot = running.full_snapshot();
    let osc = snapshot
        .modules
        .iter()
        .find(|m| m.info.id == "osc")
        .unwrap();
    let frequency = osc
        .controls
        .iter()
        .find(|c| c.meta.key == "frequency")
        .unwrap();
    assert_eq!(frequency.meta.label.as_deref(), Some("Brightness"));
    let one = running.list_controls("osc").unwrap();
    let frequency = one.iter().find(|meta| meta.key == "frequency").unwrap();
    assert_eq!(frequency.label.as_deref(), Some("Brightness"));

    // The browser engine lists through the same snapshot.
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece(listed()).to_string()).unwrap();
    let all = engine.list_controls(None).unwrap();
    assert_eq!(
        label(&all, "osc", "frequency").as_deref(),
        Some("Brightness")
    );
}

#[test]
fn a_list_that_cannot_be_read_is_refused_naming_the_module_and_the_control() {
    let entry = |module: &str, control: &str, label: Value| {
        piece(json!([{ "module": module, "control": control, "label": label }]))
    };
    let cases = [
        (
            entry("osc", "frequency", json!("x".repeat(33))),
            "longer than 32",
        ),
        (entry("osc", "frequency", json!("  ")), "blank"),
        (
            entry("osc", "frequency", json!("Bright\nness")),
            "control or line-break",
        ),
        (
            entry("osc", "frequency", json!("Bright\u{202E}ness")),
            "control or line-break",
        ),
        (
            entry("ghost", "frequency", json!("Pitch")),
            "no module 'ghost'",
        ),
        (entry("osc", "nope", json!("Pitch")), "no control 'nope'"),
        (
            entry("dac", "frequency", json!("Pitch")),
            "no control 'frequency'",
        ),
    ];
    for (document, why) in cases {
        let error = build_error(&document);
        let entry = &document["shown_controls"][0];
        let named = format!(
            "{}.{}",
            entry["module"].as_str().unwrap(),
            entry["control"].as_str().unwrap()
        );
        assert!(error.contains(&named), "{error}");
        assert!(error.contains(why), "{error}");
    }
    let twice = piece(json!([
        { "module": "osc", "control": "frequency" },
        { "module": "osc", "control": "frequency", "label": "Pitch" }
    ]));
    let error = build_error(&twice);
    assert!(
        error.contains("osc.frequency") && error.contains("more than once"),
        "{error}"
    );
}

#[test]
fn a_label_of_32_characters_is_taken_whatever_their_bytes() {
    let longest = "é".repeat(MAX_LABEL_CHARS);
    let document = piece(json!([{ "module": "osc", "control": "frequency", "label": longest }]));
    assert!(InventionBuilder::new(48_000)
        .build(invention(&document))
        .is_ok());
}

#[test]
fn a_reload_changes_the_labels_and_refuses_a_list_that_cannot_be_read() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece(listed()).to_string()).unwrap();
    let relabeled = piece(json!([{ "module": "osc", "control": "frequency", "label": "Pitch" }]));
    engine.reload(invention(&relabeled)).unwrap();
    let all = engine.list_controls(None).unwrap();
    assert_eq!(label(&all, "osc", "frequency").as_deref(), Some("Pitch"));
    assert_eq!(engine.document().unwrap().shown_controls.len(), 1);

    let wrong = piece(json!([{ "module": "osc", "control": "nope" }]));
    let error = engine.reload(invention(&wrong)).err().unwrap().to_string();
    assert!(error.contains("osc.nope"), "{error}");
    assert_eq!(engine.document().unwrap().shown_controls.len(), 1);
}

#[test]
fn removing_a_module_drops_its_entries_on_both_engines() {
    let edits: Vec<StructuralEdit> = serde_json::from_value(json!([
        { "op": "disconnect", "from": "osc", "from_port": "audio", "to": "mix", "to_port": "audio.0" },
        { "op": "remove_module", "id": "osc" }
    ]))
    .unwrap();
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&piece(listed())))
        .unwrap();
    let mut running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    running.apply_edits(&edits).unwrap();
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece(listed()).to_string()).unwrap();
    engine.apply_edits(&edits).unwrap();
    let kept = vec![ShownControl {
        module: "mix".into(),
        control: "master".into(),
        label: None,
        range: None,
    }];
    assert_eq!(running.document().unwrap().shown_controls, kept);
    assert_eq!(engine.document().unwrap().shown_controls, kept);
}

#[test]
fn retyping_a_module_forgets_its_entries() {
    use crate::invention::authored_document::{remove_module, upsert_module};
    let config = json!({});
    let mut document = invention(&piece(listed()));
    upsert_module(&mut document, "osc", "oscillator", &config, |_| true);
    assert_eq!(document.shown_controls.len(), 2, "still an oscillator");
    upsert_module(&mut document, "osc", "lfo", &config, |_| true);
    assert_eq!(document.shown_controls.len(), 1);
    remove_module(&mut document, "mix");
    assert!(document.shown_controls.is_empty());
}

/// A piece whose two-channel mixer lists its second level, labeled, and
/// its master.
fn two_channels() -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator" },
            { "id": "mix", "type": "mixer", "config": { "channel_count": 2 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "mix", "to_port": "audio.0" },
            { "from": "mix", "from_port": "audio_left", "to": "dac", "to_port": "audio_left" }
        ],
        "shown_controls": [
            { "module": "mix", "control": "level.1", "label": "Second" },
            { "module": "mix", "control": "master" }
        ]
    })
}

/// Checks that `saved`, after a swap to one channel, lists only the master
/// and rebuilds.
fn lists_only_the_master(saved: Invention) {
    let master = vec![ShownControl {
        module: "mix".into(),
        control: "master".into(),
        label: None,
        range: None,
    }];
    assert_eq!(saved.shown_controls, master);
    let rebuilt = InventionBuilder::new(48_000).build(saved);
    assert!(rebuilt.is_ok(), "{:?}", rebuilt.err());
}

fn one_channel() -> Value {
    json!({ "channel_count": 1 })
}

#[test]
fn a_swap_to_the_same_type_forgets_the_controls_it_no_longer_has_in_an_edit_batch() {
    let edits: Vec<StructuralEdit> = serde_json::from_value(json!([
        { "op": "swap_module", "id": "mix", "module_type": "mixer", "config": one_channel() }
    ]))
    .unwrap();
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&two_channels()))
        .unwrap();
    let mut running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    running.apply_edits(&edits).unwrap();
    lists_only_the_master(running.document().unwrap());

    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&two_channels().to_string()).unwrap();
    engine.apply_edits(&edits).unwrap();
    lists_only_the_master(engine.document().unwrap());
}

#[test]
fn a_live_swap_to_the_same_type_forgets_the_controls_it_no_longer_has() {
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&two_channels()))
        .unwrap();
    let running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    running
        .swap_module("mix", "mixer", &one_channel(), true)
        .unwrap();
    lists_only_the_master(running.document().unwrap());
}

#[test]
fn a_render_replacing_a_module_with_the_same_type_forgets_the_controls_it_no_longer_has() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&two_channels().to_string()).unwrap();
    engine.add_module("mix", "mixer", &one_channel()).unwrap();
    lists_only_the_master(engine.document().unwrap());
}

#[test]
fn a_control_listed_past_its_count_still_loads_as_a_write_lowering_the_count_saves_it() {
    let document = json!({
        "version": "1.0.0",
        "modules": [{ "id": "tune", "type": "melody", "config": { "degree_count": 3 } }],
        "connections": [],
        "shown_controls": [{ "module": "tune", "control": "degree.5", "label": "Sixth" }]
    });
    let built = InventionBuilder::new(48_000).build(invention(&document));
    assert!(built.is_ok(), "{:?}", built.err());
}

#[test]
fn a_built_piece_lists_its_controls_labeled_before_it_starts() {
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&piece(listed())))
        .unwrap();
    let before = runtime.list_all_controls();
    assert_eq!(
        label(&before, "osc", "frequency").as_deref(),
        Some("Brightness")
    );
    let running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    assert_eq!(before, running.list_all_controls());
}

/// Describing one module and listing the piece's controls read alike.
#[test]
fn a_module_described_reads_as_it_does_in_the_whole_piece() {
    let mut document = piece(listed());
    document["modules"][0]["name"] = json!("Lead");
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&document))
        .unwrap();
    let running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    let snapshot = running.full_snapshot();
    let mut labeled = 0;
    for module in snapshot.modules {
        let query = crate::DescribeModuleQuery {
            module_id: Some(module.info.id.clone()),
            ..Default::default()
        };
        let described = running.describe_module(&query).unwrap();
        assert_eq!(described.name, module.info.name);
        assert_eq!(described.info.inputs, module.ports.inputs);
        assert_eq!(described.info.outputs, module.ports.outputs);
        let mut listed: Vec<_> = module.controls.into_iter().map(|c| c.meta).collect();
        listed.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(described.info.controls, listed, "{}", module.info.id);
        labeled += listed.iter().filter(|meta| meta.label.is_some()).count();
    }
    assert!(labeled > 0, "the piece labels a control");
}
