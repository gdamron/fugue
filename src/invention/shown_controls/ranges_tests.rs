//! An entry's range on a piece as it loads, reloads and is edited, on a
//! module's own control and on one a development exposes.

use serde_json::json;

use super::*;
use crate::invention::core_version::CoreVersion;
use crate::invention::format::ControlRange;
use crate::invention::manual_backend::Settled;
use crate::rpc::{EditWhen, RequestState, StructuralEdit};
use crate::{ControlKind, ControlValue, ControlWrite, Invention, InventionBuilder, RenderEngine};

/// A module built as a piece holding `control` within `min` to `max` builds
/// it: its surface, and the warnings.
fn built(
    (module_type, config): (&str, Value),
    control: &str,
    (min, max): (f64, f64),
) -> Result<(ControlSurfaceInstance, Vec<String>), String> {
    let entry = ShownControl {
        module: "it".into(),
        control: control.into(),
        label: None,
        range: Some(ControlRange { min, max }),
    };
    let (built, warnings) = load_warnings::collected(|| {
        let registry = ModuleRegistry::default();
        let spec = (module_type, &config);
        build_within(&registry, spec, 48_000, &[entry], ModuleRegistry::build)
    });
    let built = built.map_err(|error| error.to_string())?;
    let warnings = warnings.iter().map(ToString::to_string).collect();
    Ok((built.control_surface.unwrap(), warnings))
}

#[test]
fn a_module_is_built_at_the_nearest_end_of_its_range() {
    let levels = ("mixer", json!({ "levels": [0.875] }));
    let (mixer, warnings) = built(levels.clone(), "level.0", (0.25, 0.5)).unwrap();
    assert_eq!(mixer.get_control("level.0").unwrap(), number(0.5));
    assert_eq!(mixer.held_range("level.0"), Some((0.25, 0.5)));
    let said = "control 'level.0' loads at 0.5, not 0.875: the piece holds it within 0.25 to 0.5";
    assert_eq!(warnings, [said]);

    let (mixer, warnings) = built(levels.clone(), "level.0", (0.5, 1.0)).unwrap();
    assert_eq!(mixer.get_control("level.0").unwrap(), number(0.875));
    assert_eq!(warnings, Vec::<String>::new());

    let refused = built(levels, "level.0", (0.0, 3.0)).err().unwrap();
    assert!(refused.contains("lies outside the range"), "{refused}");
    let whole = built(("melody", json!({})), "degree.0", (0.0, 4.0));
    let refused = whole.err().unwrap();
    assert!(refused.contains("which 'degrees' sets"), "{refused}");
}

/// A mixer, a melody, a filter and a `kit`, which exposes a mixer's level
/// as `amount` and a melody's scale and first degree, with `shown` listed.
fn piece(shown: Value) -> Value {
    let melody = |id: &str| json!({ "id": id, "type": "melody" });
    let inner = |name: &str, module: &str, control: &str| json!({ "name": name, "module": module, "control": control });
    let kit = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "amp", "type": "mixer", "config": { "levels": [0.875] } },
            melody("tune")
        ],
        "connections": [],
        "outputs": [{ "name": "audio", "from": "amp", "from_port": "audio_left" }],
        "controls": [
            inner("amount", "amp", "level.0"),
            inner("scale", "tune", "degrees"),
            inner("first", "tune", "degree.0")
        ],
        // Its own list, which narrows nothing of an instance.
        "shown_controls": [
            { "module": "amp", "control": "level.0", "range": { "min": 0.0, "max": 0.5 } }
        ]
    });
    json!({
        "version": "1.0.0",
        "developments": [{ "name": "kit", "definition": kit }],
        "modules": [
            { "id": "mix", "type": "mixer", "config": { "levels": [0.875] } },
            melody("tune"),
            { "id": "tone", "type": "filter" },
            { "id": "code", "type": "code", "config": { "script": "" } },
            { "id": "kit", "type": "kit" },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [],
        "shown_controls": shown
    })
}

fn ranged(module: &str, control: &str, min: f64, max: f64) -> Value {
    json!({ "module": module, "control": control, "range": { "min": min, "max": max } })
}

fn invention(document: &Value) -> Invention {
    Invention::from_json(&document.to_string()).unwrap()
}

fn number(value: f32) -> ControlValue {
    ControlValue::Number(value)
}

fn engine(document: &Value) -> RenderEngine {
    let mut engine = RenderEngine::new(48_000);
    engine.load_invention(invention(document)).unwrap();
    engine
}

/// What `module.key` lists as its range and its two reset values.
fn listed(engine: &RenderEngine, module: &str, key: &str) -> ((f32, f32), [ControlValue; 2]) {
    let controls = engine.list_controls(Some(module)).unwrap().remove(0).1;
    let meta = controls.into_iter().find(|meta| meta.key == key).unwrap();
    let ControlKind::Number { min, max, .. } = meta.kind else {
        panic!("{key} is no number")
    };
    let declared = meta.declared_default.unwrap_or(meta.default.clone());
    let resets = [meta.default, declared];
    ((min, max), resets)
}

/// The document keeps the number written; the piece starts at the edge, an
/// instance of a development as a module does, and says so. A control reset
/// to its loaded value lands on that edge.
#[test]
fn a_value_outside_its_range_starts_at_the_edge_and_the_load_says_so() {
    for (module, control) in [("mix", "level.0"), ("kit", "amount")] {
        let document = piece(json!([ranged(module, control, 0.25, 0.5)]));
        let engine = engine(&document);
        let kept = engine.document().unwrap();
        assert_eq!(kept.modules, invention(&document).modules, "as written");
        assert_eq!(engine.get_control(module, control).unwrap(), number(0.5));
        let (range, resets) = listed(&engine, module, control);
        assert_eq!(range, (0.25, 0.5), "{module}");
        for reset in resets {
            let written = engine
                .write_controls(&[ControlWrite::new(module, control, reset)])
                .unwrap();
            assert_eq!(written[0].value, Some(number(0.5)), "{module}");
            assert!(!written[0].clamped, "{module}: a reset is within the range");
        }
        let said = format!(
            "module '{module}': control '{control}' loads at 0.5, not 0.875: the piece holds \
             it within 0.25 to 0.5"
        );
        assert_eq!(engine.load_warnings(), [said]);
        let written = [ControlWrite::new(module, control, number(0.0))];
        let ack = engine.write_controls(&written).unwrap().remove(0);
        assert_eq!((ack.value, ack.clamped), (Some(number(0.25)), true));
    }
}

#[test]
fn a_definitions_own_list_narrows_none_of_its_instances() {
    let engine = engine(&piece(json!([])));
    assert_eq!(listed(&engine, "kit", "amount").0, (0.0, 2.0));
    assert_eq!(engine.get_control("kit", "amount").unwrap(), number(0.875));
}

#[test]
fn a_range_needs_the_core_that_first_holds_it_and_saves_as_written() {
    let mut document = invention(&piece(json!([ranged("mix", "level.0", 0.25, 0.5)])));
    document.developments.clear();
    let needed = Some(CoreVersion::SHOWN_CONTROL_RANGES);
    assert_eq!(document.features_minimum_core(), needed);
    assert!(CoreVersion::SHOWN_CONTROL_RANGES <= CoreVersion::running());
    let saved = document.to_json().unwrap();
    assert_eq!(Invention::from_json(&saved).unwrap(), document);
}

/// What a development's own range is refused for, in the same words, and a
/// control another one rewrites whole. A whole-number control takes whole
/// ends.
#[test]
fn a_range_its_control_cannot_take_is_refused_naming_both() {
    let cases = [
        (
            ranged("mix", "level.0", 0.0, 3.0),
            "lies outside the range of 'mix.level.0', 0 to 2",
        ),
        (
            ranged("mix", "level.0", 0.5, 0.25),
            "needs a finite min no greater than its max",
        ),
        (
            ranged("tone", "filter_type", 0.0, 1.0),
            "narrows only a number control",
        ),
        (
            ranged("code", "status", 0.0, 1.0),
            "narrows only a declared number control",
        ),
        (
            ranged("tune", "root_note", 48.5, 60.0),
            "must run between whole numbers",
        ),
        (
            ranged("tune", "degree.0", 0.0, 4.0),
            "which 'degrees' sets with others",
        ),
        (
            ranged("kit", "first", 0.0, 4.0),
            "which 'scale' sets with others",
        ),
        (
            json!({ "module": "mix", "control": "level.0", "range": { "max": 1.0 } }),
            "range is missing `min`",
        ),
    ];
    for (entry, why) in cases {
        let named = format!(
            "shown_controls entry {}.{}",
            entry["module"].as_str().unwrap(),
            entry["control"].as_str().unwrap()
        );
        let document = invention(&piece(json!([entry])));
        let error = match InventionBuilder::new(48_000).build(document) {
            Ok(_) => panic!("built with {entry}"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains(&named) && error.contains(why), "{error}");
    }
    let whole = engine(&piece(json!([ranged("tune", "root_note", 48.0, 55.0)])));
    assert_eq!(
        whole.get_control("tune", "root_note").unwrap(),
        number(55.0)
    );
}

/// Relabeling, moving and unlisting other entries leaves a range in force:
/// only a document without it lifts it. A module the reload builds takes
/// its range; one that plays on is refused a new one, with nothing changed.
#[test]
fn a_reload_builds_within_the_ranges_and_changes_none_that_plays() {
    let entry = ranged("mix", "level.0", 0.25, 0.5);
    let other = json!({ "module": "tone", "control": "cutoff" });
    let mut engine = engine(&piece(json!([other, entry])));
    let mut relabeled = entry.clone();
    relabeled["label"] = json!("Loudness");
    engine
        .reload(invention(&piece(json!([relabeled]))))
        .unwrap();
    assert_eq!(listed(&engine, "mix", "level.0").0, (0.25, 0.5));

    for shown in [json!([]), json!([ranged("mix", "level.0", 0.0, 0.5)])] {
        let refused = engine.reload(invention(&piece(shown))).err().unwrap();
        assert!(refused.to_string().contains("mix.level.0"), "{refused}");
        assert_eq!(listed(&engine, "mix", "level.0").0, (0.25, 0.5));
    }

    let mut added = piece(json!([entry, ranged("more", "level.0", 0.0, 0.5)]));
    let modules = added["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "more", "type": "mixer", "config": { "levels": [0.875] } }));
    let reloaded = engine.reload(invention(&added)).unwrap();
    assert_eq!(engine.get_control("more", "level.0").unwrap(), number(0.5));
    let warned = &reloaded.report.warnings;
    assert!(
        warned.iter().any(|w| w.contains("module 'more'")),
        "{warned:?}"
    );
}

/// The first sample already plays the edge, with no glide to it, of a
/// module and of a development whose first inner level lies within the range
/// and whose second does not.
#[test]
fn a_value_outside_its_range_is_built_at_the_edge() {
    let document = |levels: [f64; 2], instance: Value, shown: Value| {
        let part = |id: &str, level: f64| json!({ "id": id, "type": "mixer", "config": { "levels": [level] } });
        let wire = |from: &str, port: &str, to: &str, to_port: &str| json!({ "from": from, "from_port": port, "to": to, "to_port": to_port });
        json!({
            "version": "1.0.0",
            "developments": [{ "name": "pair", "definition": {
                "version": "1.0.0",
                "modules": [
                    { "id": "osc", "type": "oscillator" }, part("a", levels[0]), part("b", levels[1])
                ],
                "connections": [
                    wire("osc", "audio", "a", "audio.0"), wire("osc", "audio", "b", "audio.0")
                ],
                "outputs": [
                    { "name": "left", "from": "a", "from_port": "audio_left" },
                    { "name": "right", "from": "b", "from_port": "audio_left" }
                ],
                "controls": [
                    { "name": "amount", "module": "a", "control": "level.0" },
                    { "name": "amount", "module": "b", "control": "level.0" }
                ]
            } }],
            "modules": [
                { "id": "pair", "type": "pair", "config": instance },
                part("mix", levels[1]),
                { "id": "dac", "type": "dac" }
            ],
            "connections": [
                wire("pair", "left", "mix", "audio.0"),
                wire("mix", "audio_left", "dac", "audio_left"),
                wire("pair", "right", "dac", "audio_right")
            ],
            "shown_controls": shown
        })
    };
    let ranges = json!([
        ranged("pair", "amount", 0.25, 0.375),
        ranged("mix", "level.0", 0.25, 0.375)
    ]);
    let play = |document: &Value| {
        let mut heard = [0.0; 1024];
        let mut engine = engine(document);
        engine.render_interleaved(&mut heard).unwrap();
        (heard, engine.load_warnings().len())
    };
    let (held, warnings) = play(&document([0.375, 0.875], json!({}), ranges));
    let (wanted, none) = play(&document([0.375, 0.375], json!({}), json!([])));
    assert!(wanted.iter().any(|sample| *sample != 0.0));
    assert_eq!(held, wanted);
    assert_eq!((warnings, none), (2, 0));
}

/// A range on an event fires nothing as the piece loads, and one on a value
/// its module writes itself moves nothing.
#[test]
fn a_range_starts_no_event_and_no_telemetry() {
    let mut document = piece(json!([
        ranged("limit", "reduction", 3.0, 12.0),
        ranged("drums", "note_on", 36.0, 48.0)
    ]));
    let modules = document["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "limit", "type": "limiter" }));
    modules.push(json!({ "id": "drums", "type": "sample_instrument" }));
    let engine = engine(&document);
    assert_eq!(engine.load_warnings(), Vec::<String>::new());
    assert_eq!(engine.get_control("drums", "note_on").unwrap(), number(0.0));
    assert_eq!(listed(&engine, "drums", "note_on").0, (36.0, 48.0));
}

/// A swap builds within the range with no other edit beside it, offline as
/// live, timed and not; a module removed and added again has none.
#[test]
fn a_swap_alone_keeps_the_range() {
    let document = piece(json!([ranged("mix", "level.0", 0.25, 0.5)]));
    let edits = |edits: Value| serde_json::from_value::<Vec<StructuralEdit>>(edits).unwrap();
    let new = |op: &str| json!({ "op": op, "id": "mix", "module_type": "mixer", "config": { "levels": [0.875] } });
    let swap = edits(json!([new("swap_module")]));
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(&document))
        .unwrap();
    let mut live = Settled::start(runtime);
    live.running.apply_edits(&swap).unwrap();
    assert_eq!(live.get_control("mix", "level.0").unwrap(), number(0.5));

    let mut offline = engine(&document);
    offline.apply_edits(&swap).unwrap();
    assert_eq!(listed(&offline, "mix", "level.0").0, (0.25, 0.5));
    assert_eq!(offline.get_control("mix", "level.0").unwrap(), number(0.5));

    let when = EditWhen::AtSample { sample: 64 };
    let queued = offline.apply_edits_at(&swap, &when, None).unwrap();
    offline.render_interleaved(&mut [0.0; 1024]).unwrap();
    let landed = offline.request_status(&queued.id).unwrap();
    assert_eq!(landed.state, RequestState::Adopted, "{landed:?}");
    assert_eq!(listed(&offline, "mix", "level.0").0, (0.25, 0.5));

    let again = json!([{ "op": "remove_module", "id": "mix" }, new("add_module")]);
    offline.apply_edits(&edits(again)).unwrap();
    assert_eq!(listed(&offline, "mix", "level.0").0, (0.0, 2.0));
    assert_eq!(
        offline.get_control("mix", "level.0").unwrap(),
        number(0.875)
    );
}

/// A timed reload that sets a melody's whole scale rebuilds it, as nothing
/// of it can be written on the landing alone: within its range.
#[test]
fn a_timed_reload_rebuilds_within_the_range() {
    let mut document = piece(json!([ranged("tune", "root_note", 48.0, 55.0)]));
    let mut engine = engine(&document);
    document["modules"][1]["config"] = json!({ "degrees": [0, 3, 7] });
    let change = engine.plan_reload(invention(&document)).unwrap();
    let when = EditWhen::AtSample { sample: 64 };
    let queued = engine.apply_reload_at(change, &when, None).unwrap();
    engine.render_interleaved(&mut [0.0; 1024]).unwrap();
    let landed = engine.request_status(&queued.id).unwrap();
    assert_eq!(landed.state, RequestState::Adopted, "{landed:?}");
    let three = number(3.0);
    assert_eq!(engine.get_control("tune", "degree_count").unwrap(), three);
    assert_eq!(listed(&engine, "tune", "root_note").0, (48.0, 55.0));
    assert_eq!(
        engine.get_control("tune", "root_note").unwrap(),
        number(55.0)
    );
}

/// An edit batch, live and offline: a swap keeps the range, its reply says
/// a write was held, and the document records what plays. The kit holds a
/// melody, whose rules a value changes, so without the swap the batch checks
/// the write on a copy.
#[test]
fn a_batch_builds_and_writes_within_the_range() {
    let document = piece(json!([ranged("kit", "amount", 0.25, 0.5)]));
    let swap = json!({
        "op": "swap_module", "id": "kit", "module_type": "kit", "config": { "amount": 0.4375 }
    });
    let write = json!({ "op": "set_control", "module_id": "kit", "key": "amount", "value": 1.0 });
    for batch in [json!([write]), json!([swap, write])] {
        a_batch_is_held(&document, &serde_json::from_value::<Vec<_>>(batch).unwrap());
    }
}

fn a_batch_is_held(document: &Value, edits: &[StructuralEdit]) {
    let (runtime, _) = InventionBuilder::new(48_000)
        .build(invention(document))
        .unwrap();
    let mut live = Settled::start(runtime);
    let offline = engine(document);
    let reports = [
        live.running.apply_edits(edits).unwrap(),
        offline.apply_edits(edits).unwrap().batch,
    ];
    for report in reports {
        assert!(report.controls_written[0].clamped, "{report:?}");
    }
    assert_eq!(live.get_control("kit", "amount").unwrap(), number(0.5));
    assert_eq!(offline.get_control("kit", "amount").unwrap(), number(0.5));
    for saved in [live.document().unwrap(), offline.document().unwrap()] {
        let spec = saved.modules.iter().find(|spec| spec.id == "kit").unwrap();
        assert_eq!(spec.config["amount"], json!(0.5));
    }
}
