//! Lossless save round-trip: the runtime retains the authored document,
//! runtime mutations update it, and saving then reloading reproduces an
//! equivalent graph — developments intact, not flattened.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use fugue::{ControlValue, Invention, InventionBuilder, RunningInvention};

#[path = "support/pump.rs"]
mod pump;
#[path = "support/signal.rs"]
mod signal;

use pump::{Pump, RATE};
use signal::peak;

const VOICE_DEVELOPMENT: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 220.0 } },
        { "id": "amp", "type": "vca", "config": {} }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "amp", "to_port": "audio" }
    ],
    "inputs": [ { "name": "frequency", "to": "osc", "to_port": "frequency" } ],
    "outputs": [ { "name": "audio", "from": "amp", "from_port": "audio" } ],
    "controls": [ { "name": "level", "module": "amp", "control": "level" } ]
}"#;

fn invention_with_path_development(dir: &Path) -> PathBuf {
    std::fs::write(dir.join("voice.json"), VOICE_DEVELOPMENT).unwrap();
    let invention = r#"{
        "version": "1.0.0",
        "title": "save round-trip",
        "description": "exercises the retained document",
        "developments": [ { "name": "voice", "path": "voice.json" } ],
        "modules": [
            { "id": "lead", "type": "voice", "config": {} },
            { "id": "dac", "type": "dac", "config": {} }
        ],
        "connections": [
            { "from": "lead", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    }"#;
    let path = dir.join("piece.json");
    std::fs::write(&path, invention).unwrap();
    path
}

fn start_from_file(path: &Path) -> (RunningInvention, Pump) {
    pump::play(Invention::from_file(path.to_str().unwrap()).unwrap())
}

/// How long a save not told to wait is given to finish before anything is
/// rendered: far more than it needs, and far less than [`GIVES_UP`].
const HEAD_START: Duration = Duration::from_millis(20);

/// A save stops waiting for a write after this long without rendering.
const GIVES_UP: Duration = Duration::from_millis(200);

/// What a save asked for just after a write holds, when the write is
/// rendered only once the save has begun.
fn saved_just_after_a_write(
    running: RunningInvention,
    pump: &Pump,
) -> (RunningInvention, Invention) {
    let (saved, finished) = mpsc::channel();
    let save = thread::spawn(move || {
        let asked = Instant::now();
        let document = running.document_to_save();
        let gave_up = asked.elapsed() >= GIVES_UP;
        saved.send(()).unwrap();
        (running, document, gave_up)
    });
    // A save that does not wait finishes now, without the write.
    let _ = finished.recv_timeout(HEAD_START);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !save.is_finished() {
        assert!(Instant::now() < deadline, "the save never finishes");
        pump.render(1);
    }
    let (running, mut document, gave_up) = save.join().unwrap();
    if gave_up {
        // This thread stalled before it could render, which says nothing of
        // the save: ask again with the write applied.
        pump.render(1);
        document = running.document_to_save();
    }
    (running, document.expect("document retained"))
}

#[test]
fn unmodified_invention_saves_with_developments_intact() {
    let dir = tempfile::tempdir().unwrap();
    let source = invention_with_path_development(dir.path());
    let (running, _pump) = start_from_file(&source);

    let document = running.document().expect("document retained");
    running.stop();

    assert_eq!(document.title.as_deref(), Some("save round-trip"));
    assert_eq!(
        document.description.as_deref(),
        Some("exercises the retained document")
    );
    assert_eq!(document.developments.len(), 1);
    assert_eq!(document.developments[0].name, "voice");
    assert_eq!(
        document.developments[0].path.as_deref(),
        Some("voice.json"),
        "path-based development stays a path reference"
    );
    // The development instance survives as a module of the development type,
    // not flattened into its internal modules.
    let types: Vec<&str> = document
        .modules
        .iter()
        .map(|module| module.module_type.as_str())
        .collect();
    assert_eq!(types, ["voice", "dac"]);
    assert_eq!(document.connections.len(), 1);
}

#[test]
fn mutated_invention_round_trips_to_an_equivalent_graph() {
    let dir = tempfile::tempdir().unwrap();
    let source = invention_with_path_development(dir.path());
    let (running, pump) = start_from_file(&source);

    // Mutate live: add a module, wire it, tweak controls — including a
    // development-exposed control.
    running
        .add_module(
            "lfo",
            "lfo",
            &serde_json::json!({ "rate": 0.5, "waveform": "sine" }),
        )
        .unwrap();
    running
        .connect("lfo", "bipolar", "lead", "frequency")
        .unwrap();
    running
        .set_control("lead", "level", ControlValue::Number(0.7))
        .unwrap();

    let (running, document) = saved_just_after_a_write(running, &pump);
    running.stop();

    // The mutations landed in the document.
    let lfo = document
        .modules
        .iter()
        .find(|module| module.id == "lfo")
        .expect("added module appears in the document");
    assert_eq!(lfo.config["rate"], 0.5);
    let lead = document
        .modules
        .iter()
        .find(|module| module.id == "lead")
        .expect("development instance present");
    assert_eq!(lead.config["level"], 0.7);
    assert!(document
        .connections
        .iter()
        .any(|conn| conn.from == "lfo" && conn.to == "lead"));

    // Save and reload cold: the graph is equivalent and the control change
    // survives through the development instance's config.
    let saved = dir.path().join("saved.json");
    document.save_to_file(&saved).unwrap();
    let (reloaded, _pump) = start_from_file(&saved);

    let snapshot = reloaded.full_snapshot();
    assert_eq!(snapshot.modules.len(), 3);
    assert_eq!(snapshot.connections.len(), 2);
    assert_eq!(
        reloaded.get_control("lead", "level").unwrap(),
        ControlValue::Number(0.7)
    );
    reloaded.stop();
}

#[test]
fn integral_control_values_save_as_json_integers() {
    let dir = tempfile::tempdir().unwrap();
    let source = invention_with_path_development(dir.path());
    let (running, pump) = start_from_file(&source);

    running
        .set_control("lead", "level", ControlValue::Number(16.0))
        .unwrap();
    let (running, document) = saved_just_after_a_write(running, &pump);
    running.stop();

    let lead = document
        .modules
        .iter()
        .find(|module| module.id == "lead")
        .unwrap();
    // 16.0f32 lands as the integer 16, so a reload diff against an authored
    // integer sees no spurious change.
    assert!(lead.config["level"].is_i64(), "{:?}", lead.config["level"]);
    assert_eq!(lead.config["level"], 16);
}

#[test]
fn transient_control_writes_stay_out_of_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let source = invention_with_path_development(dir.path());
    let (running, pump) = start_from_file(&source);

    running
        .snapshot()
        .set_control_transient("lead", "level", ControlValue::Number(0.9))
        .unwrap();
    let document = running.document().expect("document retained");

    let lead = document
        .modules
        .iter()
        .find(|module| module.id == "lead")
        .unwrap();
    assert!(
        lead.config.get("level").is_none(),
        "transient write leaked into the document: {:?}",
        lead.config
    );
    // The live control still changed, once the audio thread applied it.
    pump.render(1);
    assert_eq!(
        running.get_control("lead", "level").unwrap(),
        ControlValue::Number(0.9)
    );
    running.stop();
}

#[test]
fn removed_module_disappears_from_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let source = invention_with_path_development(dir.path());
    let (running, _pump) = start_from_file(&source);

    running.remove_module("lead").unwrap();
    let document = running.document().expect("document retained");
    running.stop();

    assert!(document.modules.iter().all(|module| module.id != "lead"));
    assert!(document.connections.is_empty());
}

/// Saves the running piece, and starts what was saved in a new session.
fn saved_and_started(running: &RunningInvention, dir: &Path) -> (RunningInvention, Pump) {
    let saved = dir.join("saved.json");
    let document = running.document_to_save().expect("document retained");
    document.save_to_file(&saved).unwrap();
    start_from_file(&saved)
}

#[test]
fn a_disconnected_cable_stays_out_of_the_saved_piece() {
    let dir = tempfile::tempdir().unwrap();
    let piece = serde_json::json!({
        "version": "1.0.0",
        "modules": [{ "id": "lead", "type": "oscillator" }, { "id": "dac", "type": "dac" }],
        "connections": [
            { "from": "lead", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    });
    let (running, pump) = pump::play(serde_json::from_value(piece).unwrap());
    assert!(peak(&pump.left(20)) > 0.1, "the oscillator plays");

    running.disconnect("lead", "audio", "dac", "audio").unwrap();
    let (reloaded, pump) = saved_and_started(&running, dir.path());
    let snapshot = reloaded.full_snapshot();
    assert_eq!(snapshot.modules.len(), 2);
    assert!(snapshot.connections.is_empty());
    assert_eq!(peak(&pump.left(20)), 0.0);
    running.stop();
    reloaded.stop();
}

#[test]
fn a_swapped_module_is_saved_with_the_cables_it_kept() {
    let config = serde_json::json!({ "frequency": 330.0 });
    for keep in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (running, _pump) = start_from_file(&invention_with_path_development(dir.path()));
        running
            .swap_module("lead", "oscillator", &config, keep)
            .unwrap();
        let (reloaded, pump) = saved_and_started(&running, dir.path());

        let snapshot = reloaded.full_snapshot();
        let lead = (snapshot.modules.iter().find(|m| m.info.id == "lead")).unwrap();
        assert_eq!(lead.info.module_type, "oscillator", "cables kept: {keep}");
        assert_eq!(
            reloaded.get_control("lead", "frequency").unwrap(),
            ControlValue::Number(330.0)
        );
        assert_eq!(snapshot.connections.len(), usize::from(keep));
        assert_eq!(peak(&pump.left(20)) > 0.1, keep, "cables kept: {keep}");
        running.stop();
        reloaded.stop();
    }
}

#[test]
fn development_config_initializes_exposed_controls() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("voice.json"), VOICE_DEVELOPMENT).unwrap();
    let invention = r#"{
        "version": "1.0.0",
        "developments": [ { "name": "voice", "path": "voice.json" } ],
        "modules": [
            { "id": "lead", "type": "voice", "config": { "level": 0.25 } },
            { "id": "dac", "type": "dac", "config": {} }
        ],
        "connections": [
            { "from": "lead", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    }"#;
    let path = dir.path().join("piece.json");
    std::fs::write(&path, invention).unwrap();

    let (running, _pump) = start_from_file(&path);
    assert_eq!(
        running.get_control("lead", "level").unwrap(),
        ControlValue::Number(0.25)
    );
    running.stop();
}

#[test]
fn development_config_rejects_unknown_keys() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("voice.json"), VOICE_DEVELOPMENT).unwrap();
    let invention = r#"{
        "version": "1.0.0",
        "developments": [ { "name": "voice", "path": "voice.json" } ],
        "modules": [ { "id": "lead", "type": "voice", "config": { "nope": 1.0 } } ],
        "connections": []
    }"#;
    let path = dir.path().join("piece.json");
    std::fs::write(&path, invention).unwrap();

    let invention = Invention::from_file(path.to_str().unwrap()).unwrap();
    let err = InventionBuilder::new(RATE)
        .build(invention)
        .err()
        .expect("unknown development config key is a build error");
    assert!(err.to_string().contains("nope"), "{err}");
}
