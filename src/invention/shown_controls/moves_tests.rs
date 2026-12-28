//! What a piece may declare for a control of its own, and how it is
//! written.

use serde_json::{json, Value};

use crate::invention::core_version::CoreVersion;
use crate::{Invention, InventionBuilder, ModuleRegistry, RenderEngine};

/// A clock, an oscillator and a mixer, listing `shown`.
fn piece(shown: Value) -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock" },
            { "id": "osc", "type": "oscillator" },
            { "id": "mix", "type": "mixer", "config": { "levels": [0.5] } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [],
        "shown_controls": shown
    })
}

fn setting(module: &str, control: &str, min: f64, max: f64) -> Value {
    json!({ "module": module, "control": control,
            "target_range": { "min": min, "max": max } })
}

fn intensity(moves: Value) -> Value {
    json!({ "control": "intensity", "moves": moves })
}

fn both() -> Value {
    json!([
        setting("clock", "bpm", 48.5, 72.5),
        setting("mix", "level.0", 0.75, 0.25)
    ])
}

/// `entry` with `key` set to `value`.
fn with(mut entry: Value, key: &str, value: Value) -> Value {
    entry[key] = value;
    entry
}

fn refusal(document: &Value) -> String {
    let parsed = Invention::from_json(&document.to_string());
    let built = parsed.and_then(|parsed| InventionBuilder::new(48_000).build(parsed));
    built.err().expect("refused").to_string()
}

#[test]
fn an_entry_is_written_without_a_module_and_reads_back_the_same() {
    let entry = with(intensity(both()), "label", json!("Intensity"));
    let entry = with(entry, "value", json!(0.5));
    let shown = json!([entry, { "module": "mix", "control": "master" }]);
    let document = Invention::from_json(&piece(shown.clone()).to_string()).unwrap();
    assert_eq!(document.shown_controls[0].module, "piece");
    assert_eq!(
        document.shown_label("piece", "intensity"),
        Some("Intensity")
    );
    let saved = document.to_json().unwrap();
    let written: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(written["shown_controls"], shown);
    assert_eq!(Invention::from_json(&saved).unwrap(), document);

    let nested = json!({ "modules": [], "connections": [],
        "developments": [{ "name": "d", "definition": written }] });
    let nested = Invention::from_json(&nested.to_string()).unwrap();
    for document in [document, nested] {
        let needed = document.features_minimum_core();
        assert_eq!(needed, Some(CoreVersion::PIECE_CONTROLS));
    }
}

#[test]
fn an_entry_that_cannot_move_its_settings_is_refused_naming_them() {
    let one = |setting| intensity(json!([setting]));
    let narrowed = json!({ "module": "mix", "control": "level.0",
                           "range": { "min": 0.5, "max": 1.0 } });
    let calm = with(
        one(setting("piece", "intensity", 0.0, 1.0)),
        "control",
        json!("calm"),
    );
    let half = json!([{ "module": "clock", "control": "bpm", "target_range": { "min": 48 } }]);
    let bare = json!([{ "module": "clock", "control": "bpm" }]);
    let twice = json!([
        setting("clock", "bpm", 48.0, 72.0),
        setting("clock", "bpm", 60.0, 90.0)
    ]);
    let range = |min, max| {
        with(
            intensity(both()),
            "range",
            json!({ "min": min, "max": max }),
        )
    };
    let named = |entry: Value, module: &str| with(entry, "module", json!(module));
    let mut taken = piece(json!([intensity(both())]));
    taken["modules"][1]["id"] = json!("piece");
    let cases = [
        (
            json!([one(setting("ghost", "bpm", 1.0, 2.0))]),
            "piece.intensity moving 'ghost.bpm': the piece has no module",
        ),
        (
            json!([one(setting("clock", "wobble", 1.0, 2.0))]),
            "module 'clock' has no control 'wobble'",
        ),
        (
            json!([one(setting("clock", "bpm", 48.0, 1e6))]),
            "outside the range of 'clock.bpm'",
        ),
        (
            json!([narrowed, intensity(both())]),
            "moving 'mix.level.0': target_range 0.75 to 0.25 lies outside 0.5 to 1",
        ),
        (
            json!([one(setting("clock", "bpm", 60.0, 60.0))]),
            "two different, finite ends",
        ),
        (
            json!([one(setting("osc", "waveform", 0.0, 1.0))]),
            "only onto a continuous number",
        ),
        (
            json!([one(setting("clock", "beats_per_bar", 3.0, 4.0))]),
            "only onto a continuous number",
        ),
        (
            json!([one(setting("piece", "intensity", 0.0, 1.0))]),
            "cannot move another, or itself",
        ),
        (
            json!([intensity(both()), calm]),
            "piece.calm moving 'piece.intensity'",
        ),
        (
            json!([intensity(twice)]),
            "moving 'clock.bpm': it moves that setting more than once",
        ),
        (json!([intensity(json!([]))]), "`moves` is empty"),
        (
            json!([named(intensity(both()), "mix")]),
            "mix.intensity: an entry with `moves`",
        ),
        (
            json!([named(intensity(both()), "piece")]),
            "leave `module` out",
        ),
        (
            json!([intensity(both()), intensity(both())]),
            "piece.intensity: the control is listed more than once",
        ),
        (json!([intensity(half)]), "target_range is missing `max`"),
        (
            json!([intensity(bare)]),
            "target_range is missing `min` and `max`",
        ),
        (json!([range(1.0, 1.0)]), "a finite min below its max"),
        (
            json!([with(intensity(both()), "control", json!(" "))]),
            "`control` is blank",
        ),
        (
            json!([{ "module": "mix", "control": "master", "value": 1 }]),
            "only a control with `moves` declares a `value`",
        ),
        (json!([{ "control": "master" }]), "missing field `module`"),
    ];
    for (shown, why) in cases {
        let error = refusal(&piece(shown));
        assert!(error.contains(why), "{why}: {error}");
    }
    let error = refusal(&taken);
    assert!(error.contains("rename the module 'piece'"), "{error}");
}

/// One of a development's controls that also sets a module's undeclared
/// state cannot be set as the audio plays, so nothing moves it.
#[test]
fn a_setting_kept_outside_the_audio_thread_is_refused() {
    use crate::test_support::{dial::DialFactory, host_dial::HostDialFactory};
    let mut registry = ModuleRegistry::default();
    registry.register(DialFactory);
    registry.register(HostDialFactory);
    let kit = json!({
        "modules": [{ "id": "a", "type": "dial" }, { "id": "l", "type": "host_dial" }],
        "connections": [],
        "controls": [
            { "name": "mix", "module": "a", "control": "level" },
            { "name": "mix", "module": "l", "control": "rate" }
        ]
    });
    let document = json!({
        "modules": [{ "id": "kit", "type": "kit" }, { "id": "dac", "type": "dac" }],
        "connections": [],
        "developments": [{ "name": "kit", "definition": kit }],
        "shown_controls": [intensity(json!([setting("kit", "mix", 0.25, 0.75)]))]
    });
    let document = Invention::from_json(&document.to_string()).unwrap();
    let built = InventionBuilder::with_registry(48_000, registry).build(document);
    let refused = built.err().expect("refused").to_string();
    let why = "'kit.mix' is not a setting that can be moved";
    assert!(refused.contains(why), "{refused}");
}

#[test]
fn a_piece_used_as_a_development_does_not_play_its_own_controls() {
    let mut kit = piece(json!([intensity(both())]));
    kit["controls"] = json!([{ "name": "level", "module": "mix", "control": "level.0" }]);
    let document = json!({
        "modules": [{ "id": "kit", "type": "kit" }, { "id": "dac", "type": "dac" }],
        "connections": [],
        "developments": [{ "name": "kit", "definition": kit }]
    });
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    let listed = engine.list_controls(None).unwrap();
    assert!(listed.iter().all(|(module, _)| module != "piece"));
}

#[test]
fn a_setting_that_goes_takes_its_move_and_the_last_takes_the_control() {
    use crate::invention::authored_document::{remove_module, upsert_module};
    let moved = |document: &Invention| {
        let moves = document.shown_controls.first()?.moves.as_ref()?;
        Some(moves.iter().map(|m| m.module.clone()).collect::<Vec<_>>())
    };
    let shown = json!([intensity(both())]);
    let mut document = Invention::from_json(&piece(shown).to_string()).unwrap();
    upsert_module(&mut document, "mix", "mixer", &json!({}), |_| true);
    assert_eq!(moved(&document).unwrap(), ["clock", "mix"]);
    upsert_module(&mut document, "mix", "mixer", &json!({}), |_| false);
    assert_eq!(moved(&document).unwrap(), ["clock"]);
    remove_module(&mut document, "clock");
    assert!(document.shown_controls.is_empty());
}
