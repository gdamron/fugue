//! A development exposing a clamping integer control: one whole-number write
//! reaches every alias, each clamping it for itself, through nested
//! developments and through pending automation.

use serde_json::json;

use super::declared_tests::{factory, outputs_a};
use super::*;
use crate::modules::NotePlayerFactory;
use crate::test_support::development::{self, running};
use crate::test_support::dial::DialFactory;

/// Two dials: the first's clamping `steps` (1..=8) and the second's wider
/// clamping `span` (1..=64) behind one `n`, and `b_span` alone.
fn integers() -> DevelopmentFactory {
    let definition = json!({
        "version": "1.0.0",
        "modules": [{ "id": "a", "type": "dial" }, { "id": "b", "type": "dial" }],
        "connections": [],
        "outputs": [{ "name": "a", "from": "a", "from_port": "out" }],
        "controls": [
            { "name": "n", "module": "a", "control": "steps" },
            { "name": "n", "module": "b", "control": "span" },
            { "name": "b_span", "module": "b", "control": "span" }
        ]
    });
    factory("integers", definition)
}

#[test]
fn a_clamping_integer_key_takes_any_whole_number_and_each_alias_clamps_it() {
    let (graph, surface) = running(integers(), json!({ "n": 200 }));
    outputs_a(&graph);
    let read = |key: &str| surface.get_control(key).unwrap();
    assert_eq!((read("n"), read("b_span")), (8.0.into(), 64.0.into()));
    surface.set_control("n", 0.0.into()).unwrap();
    outputs_a(&graph);
    assert_eq!((read("n"), read("b_span")), (1.0.into(), 1.0.into()));
    assert!(surface.set_control("n", 2.5.into()).is_err());

    let n = surface.automation("n").unwrap();
    // An entry firing: the user's writes above held the key until now.
    n.begin(0);
    n.write_number(40.0);
    assert_eq!(n.current(), Some(8.0), "as the first alias will hold it");
    outputs_a(&graph);
    assert_eq!((read("n"), read("b_span")), (8.0.into(), 40.0.into()));
    n.write_number(1.5);
    assert_eq!(n.current(), Some(8.0), "a fraction is refused");
}

#[test]
fn a_nested_clamping_integer_takes_any_whole_number_through_the_outer_development() {
    let leaf = json!({
        "version": "1.0.0",
        "modules": [{ "id": "a", "type": "dial" }],
        "connections": [],
        "controls": [{ "name": "s", "module": "a", "control": "steps" }]
    });
    let outer = json!({
        "version": "1.0.0",
        "developments": [{ "name": "inner", "definition": leaf }],
        "modules": [{ "id": "n", "type": "inner" }],
        "connections": [],
        "controls": [{ "name": "s", "module": "n", "control": "s" }]
    });
    let built = factory("outer", outer)
        .build(48_000, &json!({ "s": 200 }))
        .unwrap();
    let s = built.control_surface.unwrap().automation("s").unwrap();
    s.write_number(-3.0);
    assert_eq!(s.current(), Some(1.0), "as the leaf dial will hold it");
}

#[test]
fn an_integer_alias_must_take_every_whole_number_its_first_does() {
    let build = |first: &str, later: &str| {
        let definition = json!({
            "version": "1.0.0",
            "modules": [{ "id": "a", "type": "dial" }, { "id": "b", "type": "dial" }],
            "connections": [],
            "controls": [
                { "name": "x", "module": "a", "control": first },
                { "name": "x", "module": "b", "control": later }
            ]
        });
        factory("integers", definition).build(48_000, &json!({}))
    };
    assert!(build("steps", "index").is_err(), "index refuses 200");
    for (first, later) in [("index", "steps"), ("span", "steps"), ("steps", "level")] {
        assert!(build(first, later).is_ok(), "{first} then {later}");
    }
}

/// A press is a note and a strength in one number: only a player reads it.
#[test]
fn a_key_of_presses_reaches_only_controls_that_read_a_press() {
    let build = |later: [&str; 2], first: [&str; 2]| {
        let mut registry = ModuleRegistry::default();
        registry.register(NotePlayerFactory);
        registry.register(DialFactory);
        let reach = |[module, control]: [&str; 2]| json!({ "name": "x", "module": module, "control": control });
        let definition = json!({
            "version": "1.0.0",
            "modules": [
                { "id": "keys", "type": "note_player" },
                { "id": "twin", "type": "note_player" },
                { "id": "dial", "type": "dial" }
            ],
            "connections": [],
            "controls": [reach(first), reach(later)]
        });
        let factory = development::factory("layered", definition, registry);
        factory
            .build(48_000, &json!({}))
            .err()
            .map(|e| e.to_string())
    };
    let press = ["keys", "note_on"];
    assert_eq!(build(["twin", "note_on"], press), None);
    for other in [["dial", "level"], ["twin", "note_off"]] {
        for (first, later) in [(press, other), (other, press)] {
            let refused = build(later, first).unwrap_or_default();
            assert!(
                refused.contains("cannot share a name; give each its own"),
                "{first:?} then {later:?}: {refused}"
            );
        }
    }
}

#[test]
fn a_clamping_integer_reads_pending_automation_as_its_module_will_hold_it() {
    let built = DialFactory.build(48_000, &json!({})).unwrap();
    let steps = built.control_surface.unwrap().automation("steps").unwrap();
    steps.write_number(200.0);
    assert_eq!(steps.current(), Some(8.0), "a ramp starts from it");
    steps.write_number(-16_777_216.0);
    // Refused: past what a client's f32 carries unambiguously.
    assert_eq!(steps.current(), Some(8.0));
}
