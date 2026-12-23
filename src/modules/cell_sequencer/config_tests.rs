//! What a cell sequencer builds with, and what its bank and mode refuse.

use super::*;
use crate::factory::ModuleFactory;
use crate::{ControlValue, ModuleRegistry};

#[test]
fn test_cells_json_round_trip() {
    let built = CellSequencerFactory.build(44_100, &serde_json::json!({}));
    let controls = built.unwrap().control_surface.unwrap();
    controls
        .set_control(
            "cells",
            ControlValue::String(
                r#"[[{"note":0},{"note":null}],[{"note":12,"gate_length":0.5}]]"#.to_string(),
            ),
        )
        .unwrap();

    let ControlValue::String(value) = controls.get_control("cells").unwrap() else {
        panic!("cells should be a string");
    };
    let parsed: Value = serde_json::from_str(&value).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 2);
}

#[test]
fn the_initial_cell_is_start_cell_and_a_written_select_cell_wins() {
    let selected = |extra: serde_json::Value| {
        let mut config = serde_json::json!({ "cells": [[0], [1], [2]] });
        config
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let built = CellSequencerFactory.build(44_100, &config).unwrap();
        built
            .control_surface
            .unwrap()
            .get_control("select_cell")
            .unwrap()
    };
    assert_eq!(selected(serde_json::json!({})), ControlValue::Number(0.0));
    assert_eq!(
        selected(serde_json::json!({ "start_cell": 2 })),
        ControlValue::Number(2.0)
    );
    // An authored write of the control records `select_cell`, which is the
    // later word.
    let both = serde_json::json!({ "start_cell": 2, "select_cell": 1 });
    assert_eq!(selected(both), ControlValue::Number(1.0));
}

#[test]
fn the_old_cell_names_are_refused() {
    let registry = ModuleRegistry::default();
    for key in [
        "selected_sequence",
        "base_note",
        "steps",
        "auto_steps",
        "sequences",
        "sequences_json",
        "grace_duration_ms",
        "current_cell",
    ] {
        let config = serde_json::json!({ key: 0 });
        let error = registry.build("cell_sequencer", 44_100, &config).err();
        let error = error.expect(key).to_string();
        assert!(error.contains(&format!("has no key '{key}'")), "{error}");
    }
}

#[test]
fn test_cell_mode_control_round_trips() {
    let seq = CellSequencer::new(44_100);
    let meta = Module::controls(&seq);
    assert_eq!(meta.iter().filter(|c| c.key == "mode").count(), 1);

    let built = CellSequencerFactory.build(44_100, &serde_json::json!({}));
    let surface = built.unwrap().control_surface.unwrap();
    assert_eq!(surface.get_control("mode").unwrap(), "loop".into());
    surface
        .set_control("mode", ControlValue::from("one_shot"))
        .unwrap();
    assert!(surface.set_control("mode", "bounce".into()).is_err());
    match surface.get_control("mode").unwrap() {
        ControlValue::String(value) => assert_eq!(value, "one_shot"),
        other => panic!("expected string mode, got {:?}", other),
    }
}

#[test]
fn bank_numbers_read_whole_floats_and_are_refused_with_their_path() {
    let build = |config: Value| {
        CellSequencerFactory
            .build(44_100, &config)
            .map(|built| built.control_surface.unwrap())
            .map_err(|error| error.to_string())
    };
    let surface = build(serde_json::json!({ "cells": [[{ "note": 2.0 }], [4.0]] })).unwrap();
    let ControlValue::String(bank) = surface.get_control("cells").unwrap() else {
        panic!("cells should be a string");
    };
    assert_eq!(bank, r#"[[{"note":2}],[{"note":4}]]"#);

    let error = build(serde_json::json!({ "cells": [[0], [1, { "note": 1.5 }]] }));
    assert_eq!(
        error.err().unwrap(),
        "cell_sequencer config 'cells[1][1].note' expects a whole number from -128 to 127, \
         got 1.5"
    );
    let error = build(serde_json::json!({ "cells": "[[{\"gate_length\": 1e39}]]" }));
    assert!(error
        .err()
        .unwrap()
        .contains("'cells[0][0].gate_length' expects a finite number"));

    // The bank control reads by the same rules at runtime.
    let error = surface
        .set_control("cells", ControlValue::from("[[2.5]]"))
        .unwrap_err();
    assert!(
        error.contains("'cells[0][0]' expects a whole number"),
        "{error}"
    );
}
