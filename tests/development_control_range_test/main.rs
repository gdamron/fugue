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

/// Every way a range can be wrong, with the numbers the error must name.
fn bad_ranges() -> Vec<(&'static str, Value, &'static str, Vec<&'static str>)> {
    vec![
        // Above the aliased lfo rate's 0.001-100.
        (
            "max above",
            kit(Some((0.5, 250.0)), None),
            "rate",
            vec!["0.5", "250", "0.001", "100"],
        ),
        // Below the aliased mixer level's 0-2.
        (
            "min below",
            kit(None, Some((-3.5, 1.5))),
            "level",
            vec!["-3.5", "1.5"],
        ),
        // Inverted.
        (
            "min above max",
            kit(Some((7.5, 2.5)), None),
            "rate",
            vec!["7.5", "2.5", "0.001", "100"],
        ),
    ]
}

#[test]
fn a_range_outside_the_aliased_range_or_inverted_is_refused_naming_everything() {
    for (label, definition, control, numbers) in bad_ranges() {
        let doc = document(definition, json!({}));
        let error = match InventionBuilder::new(RATE).build(invention(&doc)) {
            Ok(_) => panic!("{label}: a bad range was accepted"),
            Err(error) => error.to_string(),
        };
        for needle in ["kit", control].into_iter().chain(numbers) {
            assert!(
                error.contains(needle),
                "{label}: error lacks {needle:?}: {error}"
            );
        }
        // The offline engine refuses it the same way.
        let mut engine = RenderEngine::new(RATE);
        assert!(
            engine.load_json(&doc.to_string()).is_err(),
            "{label}: offline load"
        );
    }
}

#[test]
fn a_range_that_is_not_two_numbers_or_not_on_a_number_is_refused() {
    let loads = |control: &str, range: Value| {
        let mut definition = kit(None, None);
        definition["controls"][0]["control"] = json!(control);
        definition["controls"][0]["range"] = range;
        let doc = document(definition, json!({}));
        let built = serde_json::from_value(doc.clone())
            .is_ok_and(|doc| InventionBuilder::new(RATE).build(doc).is_ok());
        let offline = RenderEngine::new(RATE).load_json(&doc.to_string()).is_ok();
        assert_eq!(built, offline, "{control}: {doc}");
        built
    };
    let good = json!({ "min": 0.5, "max": 1.0 });
    assert!(loads("rate", good.clone()));
    assert!(!loads("waveform", good), "a choice has no range to narrow");
    for malformed in [
        json!({ "min": 0.5 }),
        json!({ "max": 1.0 }),
        json!({}),
        json!({ "min": "low", "max": 1.0 }),
        json!({ "min": 0.5, "max": null }),
        json!(1.0),
    ] {
        assert!(!loads("rate", malformed.clone()), "{malformed}");
    }
}

#[test]
fn a_reload_to_a_bad_range_is_refused_and_leaves_the_instance_untouched() {
    let mut rig = Rig::start(Mode::Live, &document(ranged(), json!({ "rate": 3.0 })));
    for (label, definition, _, _) in bad_ranges() {
        let refused = rig
            .running()
            .reload(invention(&document(definition, json!({}))));
        assert!(refused.is_err(), "{label}: the reload was accepted");
        assert_reads(&mut rig, "rate", 3.0, label);
        assert_bounds(&rig.controls(), "rate", (0.05, 10.0), label);
    }
}

#[test]
fn a_range_equal_to_the_aliased_range_is_accepted() {
    let doc = document(kit(Some((0.001, 100.0)), Some((0.0, 2.0))), json!({}));
    for (mode, rig) in Rig::both(&doc) {
        assert_bounds(&rig.controls(), "rate", (0.001, 100.0), mode);
        assert_bounds(&rig.controls(), "level", (0.0, 2.0), mode);
    }
}

#[test]
fn disagreeing_ranges_on_one_name_are_refused() {
    let doc = document(pair(Some((0.0, 1.0)), Some((0.0, 1.5))), json!({}));
    assert!(InventionBuilder::new(RATE).build(invention(&doc)).is_err());
}

#[test]
fn a_development_without_ranges_describes_and_clamps_as_before() {
    let doc = document(kit(None, None), json!({}));
    for (mode, mut rig) in Rig::both(&doc) {
        let controls = rig.controls();
        assert_bounds(&controls, "rate", (0.001, 100.0), mode);
        assert_bounds(&controls, "level", (0.0, 2.0), mode);
        rig.set("v", "rate", 1000.0);
        assert_reads(&mut rig, "rate", 100.0, mode);
        rig.set("v", "level", 2.0);
        assert_reads(&mut rig, "level", 2.0, mode);
    }
}

#[test]
fn a_development_without_ranges_renders_as_the_same_wiring_flat() {
    let flat = json!({
        "version": "1.0.0",
        "modules": [
            constant("src"),
            { "id": "mix", "type": "mixer",
              "config": { "channel_count": 1, "levels": [1.5] } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } },
        ],
        "connections": [
            wire("src", "audio", "mix", "audio.0"),
            wire("mix", "audio_left", "dac", "audio"),
        ],
    });
    let want = first_blocks(&flat);
    let got = first_blocks(&document(kit(None, None), json!({ "level": 1.5 })));
    for i in 0..2 {
        assert!(peak(&want[i].1) > 0.01, "{}: audible", want[i].0);
        let off = max_diff(&got[i].1, &want[i].1);
        assert!(off <= 1e-6, "{}: {off} from the flat render", got[i].0);
    }
}

#[test]
fn serializing_leaves_a_range_out_unless_one_is_declared() {
    let plain = serde_json::to_value(invention(&document(kit(None, None), json!({})))).unwrap();
    for control in plain["developments"][0]["definition"]["controls"]
        .as_array()
        .unwrap()
    {
        assert!(
            control.get("range").is_none(),
            "a control without a range gained one: {control}"
        );
    }

    let saved = serde_json::to_value(invention(&document(ranged(), json!({})))).unwrap();
    let controls = saved["developments"][0]["definition"]["controls"]
        .as_array()
        .unwrap();
    let by_name = |name: &str| controls.iter().find(|c| c["name"] == name).unwrap();
    assert_eq!(by_name("rate")["range"]["min"].as_f64(), Some(0.05));
    assert_eq!(by_name("rate")["range"]["max"].as_f64(), Some(10.0));
    assert!(by_name("gain").get("range").is_none());
}
