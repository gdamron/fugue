//! Acceptance tests for a document's `minimum_core_version`.
//!
//! A document (an invention or a development) may declare the oldest core
//! that understands it, as `"minimum_core_version": "YYYY.M.P"`. A core older
//! than that refuses the document when it is parsed, naming the required and
//! the running version, and nothing in a running session changes. A minimum
//! at or below the running core, or none at all, loads exactly as before.
//!
//! The refusal is exercised through every way a document enters the core:
//! the parsers, the offline engine, and the commands a daemon deserializes
//! for a live load or reload.

use std::path::{Path, PathBuf};

use fugue::rpc::{EditTiming, RpcCommand, RpcRequest};
use fugue::{ControlValue, Invention, InventionBuilder, RenderEngine, RunningInvention};
use serde_json::{json, Value};

mod minimum_core_version_support;
use minimum_core_version_support::*;
#[path = "support/pump.rs"]
mod pump;
#[path = "support/signal.rs"]
mod signal;
use pump::{BLOCK, RATE};
use signal::peak;

// -- entry points --------------------------------------------------------------------

type Entry = (&'static str, fn(&Value) -> Result<(), String>);

fn text<E: std::fmt::Display>(result: Result<impl Sized, E>) -> Result<(), String> {
    result.map(|_| ()).map_err(|e| e.to_string())
}

fn from_json(doc: &Value) -> Result<(), String> {
    text(Invention::from_json(&doc.to_string()))
}

fn from_file(doc: &Value) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("piece.json");
    std::fs::write(&path, doc.to_string()).unwrap();
    text(Invention::from_file(path.to_str().unwrap()))
}

fn from_value(doc: &Value) -> Result<(), String> {
    text(serde_json::from_value::<Invention>(doc.clone()))
}

fn offline_engine(doc: &Value) -> Result<(), String> {
    text(RenderEngine::new(RATE).load_json(&doc.to_string()))
}

/// A load or reload command as a client sends it, carrying `doc` verbatim.
fn command(load: bool, doc: &Value) -> Value {
    let invention = Box::new(parse(&plain()));
    let command = if load {
        RpcCommand::LoadInvention {
            invention,
            source_path: None,
            read_source: false,
            frozen: false,
            stop_on_end: false,
            end_source: None,
        }
    } else {
        RpcCommand::ReloadInvention {
            invention,
            source_path: None,
            read_source: false,
            frozen: false,
            timing: EditTiming::default(),
        }
    };
    let mut wire = serde_json::to_value(command).unwrap();
    wire["invention"] = doc.clone();
    wire
}

fn rpc_load(doc: &Value) -> Result<(), String> {
    text(serde_json::from_value::<RpcCommand>(command(true, doc)))
}

fn rpc_reload(doc: &Value) -> Result<(), String> {
    text(serde_json::from_value::<RpcCommand>(command(false, doc)))
}

/// The same commands inside the request envelope a daemon reads.
fn request(load: bool, doc: &Value) -> Value {
    let mut wire = serde_json::to_value(RpcRequest::new(RpcCommand::UnloadInvention)).unwrap();
    let inner = command(load, doc);
    for (key, value) in inner.as_object().unwrap() {
        wire[key] = value.clone();
    }
    wire
}

fn request_load(doc: &Value) -> Result<(), String> {
    text(serde_json::from_value::<RpcRequest>(request(true, doc)))
}

fn request_reload(doc: &Value) -> Result<(), String> {
    text(serde_json::from_value::<RpcRequest>(request(false, doc)))
}

const ENTRIES: [Entry; 8] = [
    ("Invention::from_json", from_json),
    ("Invention::from_file", from_file),
    ("serde Invention", from_value),
    ("RenderEngine::load_json", offline_engine),
    ("RpcCommand::LoadInvention", rpc_load),
    ("RpcCommand::ReloadInvention", rpc_reload),
    ("RpcRequest load_invention", request_load),
    ("RpcRequest reload_invention", request_reload),
];

fn assert_refused_naming(result: Result<(), String>, required: &str, label: &str) {
    let error = result.expect_err(&format!("{label}: a minimum of {required} must be refused"));
    assert!(
        error.contains(required) && error.contains(RUNNING),
        "{label}: the error must name the required ({required}) and the running ({RUNNING}) \
         version, got: {error}"
    );
}

// -- 1. a newer minimum is refused --------------------------------------------------

#[test]
fn a_document_needing_a_newer_core_is_refused_naming_both_versions() {
    let doc = declaring(plain(), FAR_FUTURE);
    for (label, enter) in ENTRIES {
        assert_refused_naming(enter(&doc), FAR_FUTURE, label);
    }
}

#[test]
fn a_development_document_needing_a_newer_core_is_refused() {
    let doc = declaring(kit_definition(false), FAR_FUTURE);
    for (label, enter) in ENTRIES {
        assert_refused_naming(enter(&doc), FAR_FUTURE, label);
    }
}

#[test]
fn an_inline_development_definition_needing_a_newer_core_is_refused() {
    let doc = kit_document(declaring(kit_definition(false), FAR_FUTURE));
    for (label, enter) in ENTRIES {
        assert_refused_naming(enter(&doc), FAR_FUTURE, label);
    }
}

#[test]
fn the_next_release_of_every_component_is_too_new() {
    let (year, month, patch) = running();
    let next = [
        format!("{year}.{month}.{}", patch + 1),
        format!("{year}.{}.0", month + 1),
        format!("{}.1.0", year + 1),
        // Longer than the running month, yet numerically larger.
        format!("{year}.{}.0", month * 10 + 1),
    ];
    for minimum in next {
        let doc = declaring(plain(), minimum.as_str());
        for (label, enter) in ENTRIES {
            assert_refused_naming(enter(&doc), &minimum, label);
        }
    }
}

/// Writes, in `dir`, a piece whose development is `development` by path;
/// returns the piece's path.
fn piece_by_path(dir: &Path, development: Value) -> PathBuf {
    let mut piece = kit_document(Value::Null);
    piece["developments"] = json!([{ "name": "kit", "path": "kit.json" }]);
    let path = dir.join("piece.json");
    std::fs::write(dir.join("kit.json"), development.to_string()).unwrap();
    std::fs::write(&path, piece.to_string()).unwrap();
    path
}

#[test]
fn a_nested_path_development_needing_a_newer_core_is_refused_when_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let development = declaring(kit_definition(false), FAR_FUTURE);
    let path = piece_by_path(dir.path(), development);

    // The parent declares nothing, so reading it may succeed; the nested
    // document is refused no later than building the graph.
    let outcome = Invention::from_file(path.to_str().unwrap())
        .map_err(|e| e.to_string())
        .and_then(|invention| text(InventionBuilder::new(RATE).build(invention)));
    assert_refused_naming(outcome, FAR_FUTURE, "a development loaded by path");
}

#[test]
fn a_nested_path_development_within_the_running_core_loads() {
    let dir = tempfile::tempdir().unwrap();
    let development = declaring(kit_definition(false), RUNNING);
    let path = piece_by_path(dir.path(), development);

    let invention = Invention::from_file(path.to_str().unwrap()).expect("parses");
    InventionBuilder::new(RATE)
        .build(invention)
        .unwrap_or_else(|e| panic!("builds: {e}"));
}

#[test]
fn a_malformed_minimum_is_refused() {
    let malformed: [Value; 7] = [
        json!("soon"),
        json!("2026.11"),
        json!("2026.11.0.1"),
        json!("v2026.11.0"),
        json!("2026.11.x"),
        json!(""),
        json!(202611),
    ];
    for minimum in malformed {
        let doc = declaring(plain(), minimum.clone());
        for (label, enter) in ENTRIES {
            assert!(
                enter(&doc).is_err(),
                "{label}: the malformed minimum {minimum} must be refused"
            );
        }
    }
}

// -- 2. a minimum at or below the running core loads ----------------------------------

/// Each component compared as a number, not as text: 2026.9.0 is older than
/// 2026.10.0, and 2026.100.0 is newer than 2026.11.0.
#[test]
fn versions_compare_numerically_per_component() {
    let declared = [
        "2026.1.0",
        "2026.8.0",
        "2026.9.0",
        "2026.10.0",
        "2026.11.0",
        "2026.12.0",
        "2026.100.0",
        "2027.1.0",
        RUNNING,
    ];
    for minimum in declared {
        let doc = declaring(plain(), minimum);
        let loads = version(minimum).unwrap() <= running();
        for (label, enter) in ENTRIES {
            match (loads, enter(&doc)) {
                (true, Ok(())) | (false, Err(_)) => {}
                (true, Err(e)) => panic!("{label}: {minimum} <= {RUNNING} must load: {e}"),
                (false, Ok(())) => panic!("{label}: {minimum} > {RUNNING} must be refused"),
            }
        }
    }
}

#[test]
fn a_minimum_equal_to_the_running_core_loads() {
    for doc in [
        declaring(plain(), RUNNING),
        kit_document(declaring(kit_definition(true), RUNNING)),
    ] {
        for (label, enter) in ENTRIES {
            enter(&doc).unwrap_or_else(|e| panic!("{label}: loads at the running core: {e}"));
        }
    }
}

fn render(doc: &Value) -> Vec<f32> {
    let mut engine = RenderEngine::new(RATE);
    engine.load_json(&doc.to_string()).expect("loads");
    engine.set_block_size(BLOCK);
    let mut buffer = vec![0.0f32; 2 * 16 * BLOCK];
    engine.render_interleaved(&mut buffer).expect("renders");
    buffer
}

#[test]
fn a_loadable_minimum_changes_nothing_else_about_the_document() {
    let cases = [
        plain(),
        kit_document(kit_definition(true)),
        kit_document(kit_definition(false)),
    ];
    for bare in cases {
        for minimum in ["2026.1.0", RUNNING] {
            let mut declared = declaring(bare.clone(), minimum);
            if let Some(spec) = (declared.get_mut("developments")).and_then(|d| d.get_mut(0)) {
                spec["definition"][FIELD] = json!(minimum);
            }
            assert_eq!(
                normalized(&declared),
                normalized(&bare),
                "the parsed document differs beyond the field (minimum {minimum})"
            );
            let (with, without) = (render(&declared), render(&bare));
            assert!(
                without.iter().any(|s| s.abs() > 1e-3),
                "the document under test must make sound"
            );
            assert_eq!(
                with, without,
                "minimum {minimum} changed the rendered samples"
            );
        }
    }
}

// -- 3. a document without the field loads ------------------------------------

#[test]
fn a_document_without_the_field_loads() {
    let cases = [
        plain(),
        kit_definition(false),
        kit_document(kit_definition(false)),
        kit_document(kit_definition(true)),
    ];
    for doc in cases {
        for (label, enter) in ENTRIES {
            enter(&doc).unwrap_or_else(|e| panic!("{label}: loads without the field: {e}"));
        }
    }
}

// -- nothing changes in the running session ---------------------------------------------

struct Session {
    running: RunningInvention,
    pump: pump::Pump,
}

impl Session {
    fn start(doc: &Value) -> Session {
        let (running, pump) = pump::play(parse(doc));
        Session { running, pump }
    }

    fn frequency(&self) -> f32 {
        self.pump.render(4);
        (self.running.get_control("osc", "frequency").unwrap())
            .as_number()
            .unwrap()
    }

    /// Each module's id and type.
    fn modules(&self) -> Vec<(String, String)> {
        let modules = self.running.full_snapshot().modules.into_iter();
        modules
            .map(|module| (module.info.id, module.info.module_type))
            .collect()
    }

    fn document(&self) -> String {
        self.running
            .document()
            .expect("retained")
            .to_json()
            .unwrap()
    }
}

#[test]
fn a_refused_reload_leaves_the_running_session_untouched() {
    let (mut session, untouched) = (Session::start(&plain()), Session::start(&plain()));
    for each in [&session, &untouched] {
        let running = &each.running;
        running
            .set_control("osc", "frequency", ControlValue::Number(330.0))
            .unwrap();
        assert_eq!(each.frequency(), 330.0);
    }
    let document_before = session.document();

    let modules_before = session.modules();

    // A piece that declares nothing reads; its development, read as the
    // reload builds, is too new.
    let dir = tempfile::tempdir().unwrap();
    let development = declaring(kit_definition(false), FAR_FUTURE);
    let path = piece_by_path(dir.path(), development);
    let too_new = Invention::from_file(path.to_str().unwrap()).expect("the piece reads");
    let refused = text(session.running.reload(too_new));
    assert_refused_naming(refused, FAR_FUTURE, "a live reload");

    assert_eq!(session.document(), document_before, "the document changed");
    assert_eq!(session.modules(), modules_before, "the modules changed");
    assert_eq!(session.frequency(), 330.0, "a control changed");
    assert_eq!(untouched.frequency(), 330.0);
    let heard = session.pump.left(16);
    assert!(peak(&heard) > 0.1, "the session stopped sounding");
    assert_eq!(heard, untouched.pump.left(16), "the sound changed");

    // A reload command whose minimum the core meets applies as usual.
    let mut next = declaring(plain(), RUNNING);
    next["modules"][0]["config"]["frequency"] = json!(440.0);
    let wire = command(false, &next);
    let Ok(RpcCommand::ReloadInvention { invention, .. }) = serde_json::from_value(wire) else {
        panic!("a reload within the running core is read");
    };
    session.running.reload(*invention).expect("reloads");
    assert_eq!(session.frequency(), 440.0);
}
