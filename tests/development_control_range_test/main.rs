//! Acceptance tests for a development's exposed control narrowing the range
//! of the inner control it aliases.
//!
//! An entry of a development's `controls` array may declare
//! `"range": { "min": .., "max": .. }`. The exposed control then reports that
//! range, clamps its starting value and every live write to it, and is
//! refused at load when the range is not within the aliased control's own.
//!
//! The development under test is a `kit`: an lfo `wobble` (inner `rate`,
//! 0.001-100 Hz) and a one-channel mixer `mix` (inner `level.0`, 0-2) fed a
//! constant, exposed as `rate`, `level` and `gain`.

use fugue::rpc::StructuralEdit;
use fugue::{
    ControlKind, ControlMeta, ControlValue, ControlWrite, DescribeModuleQuery, Invention,
    InventionBuilder, RenderEngine,
};
use serde_json::{json, Value};

mod declared;
mod refused;
mod unranged;
mod writes;

#[path = "../support/document.rs"]
mod document;
#[path = "../support/either_way.rs"]
mod either_way;
#[path = "../support/signal.rs"]
mod signal;

use document::conn as wire;

use either_way::{Mode, Rig, BLOCK, RATE};
use signal::{max_diff, peak};

/// The first 24 ms: a glide from a default to the set value would show.
const WINDOW: usize = 18 * BLOCK;

// -- documents -----------------------------------------------------------------

/// An exposed-control entry; `range` is left out when `None`.
fn exposed(name: &str, module: &str, control: &str, r: Option<(f64, f64)>) -> Value {
    let mut entry = json!({ "name": name, "module": module, "control": control });
    if let Some((min, max)) = r {
        entry["range"] = json!({ "min": min, "max": max });
    }
    entry
}

fn constant(id: &str) -> Value {
    json!({ "id": id, "type": "oscillator",
            "config": { "waveform": "square", "frequency": 0.001 } })
}

/// The `kit` definition: `rate` and `level` take the given ranges, `gain`
/// aliases `level.0` too and never declares one.
fn kit(rate: Option<(f64, f64)>, level: Option<(f64, f64)>) -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "wobble", "type": "lfo", "config": { "rate": 2.0, "waveform": "sine" } },
            constant("src"),
            { "id": "mix", "type": "mixer", "config": { "channel_count": 1 } },
        ],
        "connections": [ wire("src", "audio", "mix", "audio.0") ],
        "outputs": [ { "name": "audio", "from": "mix", "from_port": "audio_left" } ],
        "controls": [
            exposed("rate", "wobble", "rate", rate),
            exposed("level", "mix", "level.0", level),
            exposed("gain", "mix", "level.0", None),
        ],
    })
}

/// Two constants into a two-channel mixer, both channels behind one exposed
/// `level` (a fan-out); each entry declares the range given.
fn pair(first: Option<(f64, f64)>, second: Option<(f64, f64)>) -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            constant("a"),
            constant("b"),
            { "id": "mix", "type": "mixer", "config": { "channel_count": 2 } },
        ],
        "connections": [
            wire("a", "audio", "mix", "audio.0"),
            wire("b", "audio", "mix", "audio.1"),
        ],
        "outputs": [ { "name": "audio", "from": "mix", "from_port": "audio_left" } ],
        "controls": [
            exposed("level", "mix", "level.0", first),
            exposed("level", "mix", "level.1", second),
        ],
    })
}

/// A main graph holding one instance `v` of the development `kit`.
fn document(kit_definition: Value, config: Value) -> Value {
    json!({
        "version": "1.0.0",
        "developments": [ { "name": "kit", "definition": kit_definition } ],
        "modules": [
            { "id": "v", "type": "kit", "config": config },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } },
        ],
        "connections": [ wire("v", "audio", "dac", "audio") ],
    })
}

fn invention(doc: &Value) -> Invention {
    serde_json::from_value(doc.clone()).unwrap_or_else(|e| panic!("parses: {e}\n{doc:#}"))
}

// -- rigs ------------------------------------------------------------------------

impl Rig {
    fn both(doc: &Value) -> [(&'static str, Rig); 2] {
        [
            ("offline", Rig::start(Mode::Offline, doc)),
            ("live", Rig::start(Mode::Live, doc)),
        ]
    }

    /// A live instance of the ranged kit.
    fn live() -> Rig {
        Rig::start(Mode::Live, &document(ranged(), json!({})))
    }

    /// The instance's control `key`, once the audio thread has had its blocks.
    fn read(&mut self, key: &str) -> f32 {
        self.render(4 * BLOCK);
        self.get("v", key)
    }

    fn controls(&self) -> Vec<ControlMeta> {
        match self {
            Rig::Offline(engine) => engine.list_controls(Some("v")).unwrap().remove(0).1,
            Rig::Live(running, _) => running.list_controls("v").unwrap(),
        }
    }
}

// -- readings ----------------------------------------------------------------------

fn bounds(controls: &[ControlMeta], key: &str) -> (f32, f32) {
    let meta = controls
        .iter()
        .find(|c| c.key == key)
        .unwrap_or_else(|| panic!("no control {key}"));
    match meta.kind {
        ControlKind::Number { min, max, .. } => (min, max),
        _ => panic!("{key} is not a number control"),
    }
}

fn near(got: f32, want: f32) -> bool {
    (got - want).abs() <= 1e-4 * want.abs().max(1.0)
}

fn assert_bounds(controls: &[ControlMeta], key: &str, want: (f32, f32), label: &str) {
    let got = bounds(controls, key);
    assert!(
        near(got.0, want.0) && near(got.1, want.1),
        "{label}: {key} reports {got:?}, wanted {want:?}"
    );
}

fn assert_reads(rig: &mut Rig, key: &str, want: f32, label: &str) {
    let got = rig.read(key);
    assert!(near(got, want), "{label}: {key} reads {got}, wanted {want}");
}

/// The first `WINDOW` left-channel samples of `doc`, offline and live.
fn first_blocks(doc: &Value) -> [(&'static str, Vec<f32>); 2] {
    Rig::both(doc).map(|(name, mut rig)| (name, rig.render(WINDOW)))
}

const NARROWED: (f64, f64) = (0.05, 10.0);
const LEVEL: (f64, f64) = (0.0, 1.0);

fn ranged() -> Value {
    kit(Some(NARROWED), Some(LEVEL))
}
