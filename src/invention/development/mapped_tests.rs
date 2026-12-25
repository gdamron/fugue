//! A mapped development control (an entry with a `target_range`, see
//! `entries`) on the paths the outside cannot reach alone: a request ramp
//! starts from the control's own value (`BeatHost::current`), a request
//! applies mapped and acknowledges the control's value, automation writes
//! each alias mapped and ramps on from the control's value, and a mapped
//! control reaching another development's mapped control maps twice. A
//! mapped control lists what its entries declare, and entries disagreeing
//! on it are refused.

use serde_json::json;

use super::declared_tests::factory;
use super::*;
use crate::control_request::{apply_declared, BeatHost, ControlTarget, RtValue};
use crate::test_support::development::{running, ALONE};

/// `tone`, 0 to 10, over dial `a`'s level up and dial `b`'s down, with
/// unmapped probes `a` and `b` beside it.
fn tones() -> DevelopmentFactory {
    factory(
        "tones",
        json!({
            "version": "1.0.0",
            "modules": [{ "id": "a", "type": "dial" }, { "id": "b", "type": "dial" }],
            "connections": [],
            "outputs": [{ "name": "a", "from": "a", "from_port": "out" }],
            "controls": [
                { "name": "tone", "module": "a", "control": "level",
                  "range": { "min": 0, "max": 10 }, "target_range": { "min": 0, "max": 1 } },
                { "name": "tone", "module": "b", "control": "level",
                  "target_range": { "min": 1, "max": 0 } },
                { "name": "a", "module": "a", "control": "level" },
                { "name": "b", "module": "b", "control": "level" }
            ]
        }),
    )
}

fn target(graph: &crate::invention::graph::SignalGraph, key: &str) -> ControlTarget {
    let (module_idx, _, instance) = graph.modules.get_full(ALONE).unwrap();
    let control = instance
        .module()
        .declared()
        .unwrap()
        .0
        .resolve(key)
        .unwrap();
    ControlTarget {
        generation: 0,
        module_idx,
        control,
    }
}

fn number(surface: &ControlSurfaceInstance, key: &str) -> f32 {
    surface.get_control(key).unwrap().as_number().unwrap()
}

#[test]
fn a_request_applies_mapped_and_a_ramp_starts_from_the_controls_own_value() {
    let (graph, surface) = running(tones(), json!({ "tone": 2.5 }));
    let mut graph = graph.lock().unwrap();
    let tone = target(&graph, "tone");
    // Started mapped, and a request ramp starts from 2.5, not 0.25.
    assert_eq!((number(&surface, "a"), number(&surface, "b")), (0.25, 0.75));
    assert_eq!(BeatHost::current(&mut *graph, &tone), Some(2.5));
    let module = graph.modules[ALONE].module_mut();
    assert_eq!(
        module.apply(tone.control, RtValue::F32(7.5)),
        Ok(RtValue::F32(7.5))
    );
    // Held within the range before it is mapped, and acknowledged so.
    apply_declared(module, tone.control, RtValue::F32(12.0)).unwrap();
    assert_eq!((number(&surface, "a"), number(&surface, "b")), (1.0, 0.0));
    assert_eq!(number(&surface, "tone"), 10.0);
    assert_eq!(BeatHost::current(&mut *graph, &tone), Some(10.0));
    // Another key moving an alias leaves the control's own value alone.
    let a = target(&graph, "a");
    apply_declared(
        graph.modules[ALONE].module_mut(),
        a.control,
        RtValue::F32(0.5),
    )
    .unwrap();
    assert_eq!(number(&surface, "tone"), 10.0);
    assert_eq!(surface.held_range("tone"), Some((0.0, 10.0)));
}

#[test]
fn automation_writes_each_alias_mapped_and_ramps_on_from_the_controls_value() {
    let (graph, surface) = running(tones(), json!({ "tone": 5.0 }));
    let automation = surface.automation("tone").unwrap();
    assert_eq!(automation.current(), Some(5.0));
    assert!(automation.write_number(2.0));
    // Kept by the control at once, as no alias holds it.
    assert_eq!(automation.current(), Some(2.0));
    graph.lock().unwrap().modules[ALONE]
        .module_mut()
        .process(64);
    assert_eq!((number(&surface, "a"), number(&surface, "b")), (0.2, 0.8));
    assert_eq!(number(&surface, "tone"), 2.0);
}

#[test]
fn a_mapped_control_onto_another_developments_mapped_control_maps_twice() {
    let inner = json!({
        "version": "1.0.0",
        "modules": [{ "id": "a", "type": "dial" }],
        "connections": [],
        "controls": [
            { "name": "tone", "module": "a", "control": "level",
              "range": { "min": 0, "max": 10 }, "target_range": { "min": 0, "max": 1 } },
            { "name": "a", "module": "a", "control": "level" }
        ]
    });
    let outer = json!({
        "version": "1.0.0",
        "developments": [{ "name": "inner", "definition": inner }],
        "modules": [{ "id": "n", "type": "inner" }],
        "connections": [],
        "controls": [
            { "name": "bright", "module": "n", "control": "tone",
              "range": { "min": 0, "max": 1 }, "target_range": { "min": 10, "max": 0 } },
            { "name": "tone", "module": "n", "control": "tone" },
            { "name": "a", "module": "n", "control": "a" }
        ]
    });
    let (graph, surface) = running(factory("outer", outer), json!({ "bright": 0.25 }));
    let mut graph = graph.lock().unwrap();
    assert_eq!(number(&surface, "bright"), 0.25);
    assert_eq!(number(&surface, "tone"), 7.5);
    assert_eq!(number(&surface, "a"), 0.75);
    let bright = target(&graph, "bright");
    apply_declared(
        graph.modules[ALONE].module_mut(),
        bright.control,
        RtValue::F32(1.0),
    )
    .unwrap();
    assert_eq!(
        (number(&surface, "tone"), number(&surface, "a")),
        (0.0, 0.0)
    );
    assert_eq!(BeatHost::current(&mut *graph, &bright), Some(1.0));
}

/// Why the development `tones` over dials `a` and `b`, exposing
/// `controls`, does not build.
fn refused(controls: serde_json::Value) -> String {
    let definition = json!({
        "version": "1.0.0",
        "modules": [{ "id": "a", "type": "dial" }, { "id": "b", "type": "dial" }],
        "connections": [],
        "controls": controls
    });
    let built = factory("tones", definition).build(48_000, &json!({}));
    built.err().expect("refused").to_string()
}

#[test]
fn a_target_range_spanning_nothing_or_differing_ranges_are_refused_by_entry() {
    let point = refused(json!([
        { "name": "tone", "module": "a", "control": "level",
          "range": { "min": 0, "max": 1 }, "target_range": { "min": 0.5, "max": 0.5 } }
    ]));
    assert!(
        point.contains("'tones' control 'tone' entry 'a.level'"),
        "{point}"
    );
    assert!(point.contains("two different, finite ends"), "{point}");
    let ranges = refused(json!([
        { "name": "tone", "module": "a", "control": "level", "range": { "min": 0, "max": 1 } },
        { "name": "tone", "module": "b", "control": "level", "range": { "min": 0, "max": 0.5 } }
    ]));
    assert!(
        ranges.contains("'tones' control 'tone' entry 'b.level'"),
        "{ranges}"
    );
}

#[test]
fn an_unmapped_entry_started_outside_the_range_starts_at_the_controls_start() {
    let (_, surface) = running(
        factory(
            "levels",
            json!({
                "version": "1.0.0",
                "modules": [
                    { "id": "a", "type": "vca", "config": { "level": 0.5 } },
                    { "id": "b", "type": "vca" }
                ],
                "connections": [],
                "controls": [
                    { "name": "x", "module": "a", "control": "level",
                      "range": { "min": 0, "max": 0.5 }, "target_range": { "min": 0, "max": 1 } },
                    { "name": "x", "module": "b", "control": "level" },
                    { "name": "a", "module": "a", "control": "level" },
                    { "name": "b", "module": "b", "control": "level" }
                ]
            }),
        ),
        json!({}),
    );
    // `a` starts at 0.5, so `x` at 0.25, and `b` (at 1, outside 0 to 0.5)
    // with it.
    assert_eq!(number(&surface, "x"), 0.25);
    assert_eq!((number(&surface, "a"), number(&surface, "b")), (0.5, 0.25));
}

/// What `name` lists in `surface`.
fn listed(surface: &ControlSurfaceInstance, name: &str) -> crate::ControlMeta {
    let controls = surface.controls();
    controls.into_iter().find(|meta| meta.key == name).unwrap()
}

#[test]
fn a_mapped_control_lists_what_its_entries_declare_and_borrows_nothing() {
    let (_, surface) = running(
        factory(
            "tones",
            json!({
                "version": "1.0.0",
                "modules": [{ "id": "a", "type": "dial" }, { "id": "b", "type": "dial" }],
                "connections": [],
                "controls": [
                    { "name": "tone", "module": "a", "control": "level",
                      "range": { "min": 0, "max": 10 }, "target_range": { "min": 0, "max": 1 } },
                    { "name": "tone", "module": "b", "control": "level",
                      "target_range": { "min": 1, "max": 0 }, "unit": "steps",
                      "description": "How bright it sounds" },
                    { "name": "a", "module": "a", "control": "level",
                      "range": { "min": 0.1, "max": 1 }, "scale": "log", "unit": "gain" }
                ]
            }),
        ),
        json!({}),
    );
    let tone = listed(&surface, "tone");
    assert_eq!(tone.description, "How bright it sounds");
    let crate::ControlKind::Number { min, max, hints } = tone.kind else {
        panic!("tone lists a number");
    };
    assert_eq!(
        (min, max, hints.unit.as_deref()),
        (0.0, 10.0, Some("steps"))
    );
    assert_eq!(hints.scale, None);
    // Unmapped: borrows its target's description, with its own display scale.
    let a = listed(&surface, "a");
    assert_eq!(a.description, "Output level");
    let crate::ControlKind::Number { hints, .. } = a.kind else {
        panic!("a lists a number");
    };
    assert_eq!(
        (hints.unit.as_deref(), hints.scale),
        (Some("gain"), Some(crate::ControlScale::Log))
    );
}

#[test]
fn entries_disagreeing_on_what_their_name_lists_are_refused_by_name() {
    let units = refused(json!([
        { "name": "tone", "module": "a", "control": "level", "unit": "dB" },
        { "name": "tone", "module": "b", "control": "level", "unit": "Hz" }
    ]));
    assert!(
        units.contains("'tones' control 'tone' entry 'b.level'"),
        "{units}"
    );
    assert!(units.contains("different units"), "{units}");
    let log = refused(json!([
        { "name": "tone", "module": "a", "control": "level", "scale": "log" }
    ]));
    assert!(log.contains("entry 'a.level'"), "{log}");
    assert!(
        log.contains("log scale needs a range starting above zero"),
        "{log}"
    );
}
