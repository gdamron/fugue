//! What a piece may list as its directions, how the list is kept, and what
//! an edit leaves of it.

use serde_json::{json, Value};

use crate::rpc::StructuralEdit;
use crate::{CoreVersion, Invention, InventionBuilder, NullBackend, RenderEngine};

/// A clock, an oscillator and a filter into a mixer, offering `directions`.
pub(super) fn piece(directions: Value) -> Value {
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 100.0 } },
            { "id": "osc", "type": "oscillator" },
            { "id": "tone", "type": "filter" },
            { "id": "mix", "type": "mixer", "config": { "levels": [0.5] } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [],
        "shown_controls": [
            { "control": "intensity", "label": "Intensity", "moves": [
                { "module": "osc", "control": "frequency",
                  "target_range": { "min": 200.0, "max": 1000.0 } }
            ] },
            { "module": "tone", "control": "resonance", "range": { "min": 0.0, "max": 0.5 } }
        ],
        "directions": directions
    })
}

fn to(module: &str, control: &str, value: impl Into<Value>) -> Value {
    json!({ "module": module, "control": control, "to": value.into() })
}

fn by(module: &str, control: &str, amount: f64) -> Value {
    json!({ "module": module, "control": control, "by": amount })
}

fn between(module: &str, control: &str, min: f64, max: f64) -> Value {
    json!({ "module": module, "control": control, "between": { "min": min, "max": max } })
}

fn direction(control: &str, changes: &[Value]) -> Value {
    json!({ "control": control, "label": "A way", "means": "Goes that way.", "changes": changes })
}

fn words_only(control: &str) -> Value {
    json!({ "control": control, "label": "A way", "means": "Goes that way." })
}

/// `entry` with `key` set to `value`.
fn with(mut entry: Value, key: &str, value: Value) -> Value {
    entry[key] = value;
    entry
}

fn invention(document: &Value) -> Invention {
    Invention::from_json(&document.to_string()).unwrap()
}

fn refusal(document: &Value) -> Option<String> {
    let built = InventionBuilder::new(48_000).build(invention(document));
    built.err().map(|error| error.to_string())
}

/// Every kind of change, and one direction in words only.
fn every_kind() -> Value {
    let calmer = [
        by("clock", "bpm", -8.0),
        to("tone", "cutoff", 600),
        to("tone", "bypass", true),
        to("osc", "waveform", "sine"),
        between("mix", "level.0", 0.25, 0.75),
        by("clock", "beats_per_bar", 1.0),
        by("piece", "intensity", -0.25),
        to("clock", "reset", true),
    ];
    json!([
        with(direction("calmer", &calmer), "over_beats", json!(8.0)),
        words_only("sparser"),
    ])
}

#[test]
fn a_list_loads_and_saves_as_written_and_a_document_without_one_saves_without_it() {
    let written = piece(every_kind());
    assert_eq!(refusal(&written), None);
    let document = invention(&written);
    let saved = document.to_json().unwrap();
    let read: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(read["directions"], written["directions"]);
    assert_eq!(invention(&read), document);

    let saved = invention(&piece(json!([]))).to_json().unwrap();
    assert!(!saved.contains("directions"), "{saved}");
}

#[test]
fn only_changes_need_the_core_that_makes_them() {
    let plain = invention(&piece(json!([])));
    let words = invention(&piece(json!([words_only("sparser")])));
    assert_eq!(words.features_minimum_core(), plain.features_minimum_core());
    let plays = invention(&piece(every_kind()));
    let needed = Some(CoreVersion::DIRECTIONS);
    assert_eq!(plays.features_minimum_core(), needed);
    assert_eq!(
        plays.as_built(),
        plain.as_built(),
        "a development brings none"
    );
}

#[test]
fn a_list_that_cannot_be_read_or_carried_out_is_refused_naming_the_direction() {
    let nine: Vec<Value> = (0..9).map(|n| words_only(&format!("way{n}"))).collect();
    let twice = [to("clock", "bpm", 90), by("clock", "bpm", 2.0)];
    let along = [by("osc", "frequency", 2.0), by("piece", "intensity", 0.5)];
    let fires = direction("calmer", &[to("piece", "sparser", true)]);
    let words = [
        ("label", json!("  "), "'calmer': its label is blank"),
        ("label", json!("x".repeat(33)), "label is longer than 32"),
        ("means", json!(""), "'calmer': its `means` is blank"),
        (
            "means",
            json!("x".repeat(161)),
            "`means` is longer than 160",
        ),
        ("means", json!("Slow.\nFast."), "line-break"),
        ("control", json!(" "), "direction 1: its `control` is blank"),
        ("over_beats", json!(-1.0), "`over_beats` is -1"),
        ("over_beats", json!(64.5), "`over_beats` is 64.5"),
    ];
    let none = json!({ "module": "clock", "control": "bpm" });
    let halved = with(none.clone(), "between", json!({ "min": 60 }));
    let two = with(to("clock", "bpm", 90), "by", json!(2.0));
    let changes = [
        (
            to("ghost", "bpm", 90),
            "'ghost.bpm': the piece has no module 'ghost'",
        ),
        (to("clock", "wobble", 90), "'clock' has no control 'wobble'"),
        (none, "exactly one of"),
        (two, "exactly one of"),
        (by("tone", "bypass", 1.0), "`by` moves a number"),
        (by("clock", "reset", 1.0), "`by` moves a number"),
        (by("clock", "beats_per_bar", 0.5), "it holds whole numbers"),
        (
            between("osc", "waveform", 0.0, 1.0),
            "`between` picks a number",
        ),
        (
            between("tone", "resonance", 0.1, 0.9),
            "`max` of `between` is 0.9",
        ),
        (
            between("clock", "bpm", 120.0, 90.0),
            "no `min` above its `max`",
        ),
        (halved, "`between` needs a `min` and a `max`"),
        (
            to("tone", "cutoff", 1e6),
            "1000000, which is outside its range",
        ),
        (to("tone", "resonance", 0.75), "outside its range, 0 to 0.5"),
        (to("osc", "waveform", "wobbly"), "expects one of"),
        (
            to("clock", "elapsed", 4),
            "'clock.elapsed': it is read-only",
        ),
        (to("piece", "nope", 1), "no control 'nope' of its own"),
        (to("piece", "intensity", 2), "outside its range, 0 to 1"),
    ];
    let lists = [
        (json!(nine), "'way8': a piece has at most 8"),
        (
            json!([{ "control": "calmer", "means": "Slower." }]),
            "label is blank",
        ),
        (
            json!([words_only("a"), words_only("a")]),
            "'a': another direction has",
        ),
        (
            json!([words_only("intensity")]),
            "one of the piece's own controls",
        ),
        (
            json!([direction("calmer", &twice)]),
            "that setting more than once",
        ),
        (
            json!([direction("calmer", &along)]),
            "both reach one setting",
        ),
        (
            json!([words_only("sparser"), fires]),
            "cannot fire a direction",
        ),
    ];
    let words =
        words.map(|(key, value, why)| (json!([with(words_only("calmer"), key, value)]), why));
    let changes = changes.map(|(change, why)| (json!([direction("calmer", &[change])]), why));
    for (directions, why) in words.into_iter().chain(changes).chain(lists) {
        let refused = refusal(&piece(directions.clone())).expect(why);
        assert!(
            refused.contains("direction '") || why.contains("direction 1"),
            "{refused}"
        );
        assert!(refused.contains(why), "{refused}\nnot: {why}\n{directions}");
    }
}

#[test]
fn beats_need_a_clock_and_a_module_cannot_take_the_name_they_are_reached_by() {
    let mut still = piece(json!([with(
        words_only("calmer"),
        "over_beats",
        json!(4.0)
    )]));
    still["modules"].as_array_mut().unwrap().remove(0);
    let refused = refusal(&still).unwrap();
    assert!(
        refused.contains("'calmer': `over_beats` needs a clock"),
        "{refused}"
    );
    still["directions"][0]["over_beats"] = json!(0.0);
    assert_eq!(refusal(&still), None);

    let mut taken = piece(json!([direction("calmer", &[to("tone", "cutoff", 600)])]));
    taken["shown_controls"] = json!([]);
    taken["modules"][1]["id"] = json!("piece");
    let refused = refusal(&taken).unwrap();
    assert!(refused.contains("rename the module 'piece'"), "{refused}");
    taken["directions"] = json!([words_only("calmer")]);
    assert_eq!(refusal(&taken), None, "words alone take no name");
}

/// A piece with a script, an agent, and a development whose keys reach one,
/// a filter and both.
fn hosts(change: Value) -> Value {
    let mut document = piece(json!([direction("calmer", &[change])]));
    let key = |name: &str, module: &str, control: &str| json!({ "name": name, "module": module, "control": control });
    document["developments"] = json!([{ "name": "scripted", "definition": {
        "modules": [
            { "id": "code", "type": "code", "config": { "script": "" } },
            { "id": "tone", "type": "filter" }
        ],
        "connections": [],
        "controls": [
            key("run", "code", "enabled"),
            key("dark", "tone", "bypass"),
            key("dim", "tone", "cutoff"),
            key("dull", "tone", "cutoff"),
            key("both", "tone", "bypass"),
            key("both", "code", "enabled")
        ]
    } }]);
    let modules = document["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "code", "type": "code", "config": { "script": "" } }));
    modules.push(json!({ "id": "agent", "type": "agent", "config": { "enabled": false } }));
    modules.push(json!({ "id": "voice", "type": "scripted" }));
    document
}

#[test]
fn no_direction_reaches_a_script_or_an_agent_even_through_a_development() {
    for (module, control, value) in [
        ("code", "enabled", json!(true)),
        ("code", "tick_rate", json!(2)),
        ("agent", "trigger", json!(true)),
        ("agent", "cooldown", json!(2)),
        ("voice", "run", json!(true)),
        ("voice", "both", json!(true)),
    ] {
        let refused = refusal(&hosts(to(module, control, value))).unwrap();
        let why = format!("'{module}.{control}': a direction never changes what runs a script");
        assert!(refused.contains(&why), "{refused}");
    }
    let refused = refusal(&hosts(to("agent", "prompt", "Go."))).unwrap();
    assert!(refused.contains("'agent.prompt'"), "{refused}");
    assert_eq!(refusal(&hosts(to("voice", "dark", true))), None);
    for (module, control) in [("code", "tick_rate"), ("agent", "cooldown")] {
        let mut document = hosts(to("piece", "rate", 1));
        let setting = json!({ "module": module, "control": control, "target_range": { "min": 1.0, "max": 9.0 } });
        document["shown_controls"] = json!([{ "control": "rate", "moves": [setting] }]);
        let refused = refusal(&document).unwrap();
        let why = "'piece.rate': a direction never changes what runs a script";
        assert!(refused.contains(why), "{refused}");
    }
}

#[test]
fn a_direction_reaches_a_setting_once_whatever_the_keys() {
    let mut document = hosts(to("voice", "dim", 600));
    assert_eq!(refusal(&document), None);
    let both = [to("voice", "dim", 600), by("voice", "dull", 50.0)];
    document["directions"] = json!([direction("calmer", &both)]);
    let refused = refusal(&document).unwrap();
    let why = "'voice.dull': it also changes 'voice.dim', and both reach one setting";
    assert!(refused.contains(why), "{refused}");
}

#[test]
fn a_development_brings_no_directions_of_its_own() {
    // One that a piece of its own would refuse: it lists a module it lacks.
    let inner = piece(json!([direction("calmer", &[to("ghost", "bpm", 90)])]));
    let document = json!({
        "modules": [{ "id": "inner", "type": "whole" }], "connections": [],
        "developments": [{ "name": "whole", "definition": inner }]
    });
    assert_eq!(refusal(&document), None);
}

/// What the document holds after `edits`, live and offline.
fn edited(document: &Value, edits: Value) -> Invention {
    let edits: Vec<StructuralEdit> = serde_json::from_value(edits).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(document))
        .unwrap();
    let mut running = runtime
        .start_with_backend(NullBackend::new(48_000))
        .unwrap();
    running.apply_edits(&edits).unwrap();
    let mut engine = RenderEngine::new(48_000);
    engine.load_invention(invention(document)).unwrap();
    engine.apply_edits(&edits).unwrap();
    let kept = running.document().unwrap();
    assert_eq!(engine.document().unwrap().directions, kept.directions);
    let reopened = invention(&serde_json::to_value(&kept).unwrap());
    let rebuilt = InventionBuilder::new(48_000).build(reopened);
    assert!(rebuilt.is_ok(), "{:?}", rebuilt.err());
    kept
}

#[test]
fn removing_a_module_drops_the_changes_naming_it_and_keeps_the_words() {
    let darker = [to("tone", "cutoff", 600), by("clock", "bpm", -8.0)];
    let document = piece(json!([
        with(direction("darker", &darker), "over_beats", json!(8.0)),
        direction(
            "lower",
            &[
                by("piece", "intensity", -0.5),
                to("osc", "waveform", "sine")
            ]
        ),
        words_only("sparser"),
    ]));
    let left = edited(&document, json!([{ "op": "remove_module", "id": "tone" }]));
    let left = &left.directions;
    assert_eq!(left.len(), 3);
    assert_eq!(left[0].changes.len(), 1);
    assert_eq!(left[0].changes[0].module, "clock");
    assert_eq!(left[0].over_beats, Some(8.0));
    assert_eq!(left[1].changes.len(), 2);

    // The oscillator goes, and with it the piece's own control that moved
    // only it; then the clock, and with it the beats to glide over.
    let gone = json!([
        { "op": "remove_module", "id": "osc" },
        { "op": "remove_module", "id": "clock" }
    ]);
    let left = edited(&document, gone).directions;
    assert!(!left[1].plays());
    assert_eq!(
        (&*left[1].label, &*left[1].means),
        ("A way", "Goes that way.")
    );
    assert_eq!(left[0].changes.len(), 1);
    assert_eq!(left[0].over_beats, None);
}
