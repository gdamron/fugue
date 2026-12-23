//! What a cell sequencer builds with, and what its bank and mode refuse.

use super::*;
use crate::factory::ModuleFactory;
use crate::invention::load_warnings::collected;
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

#[test]
fn cells_that_are_not_arrays_are_refused() {
    let build = |config: serde_json::Value| CellSequencerFactory.build(44_100, &config);
    for config in [
        serde_json::json!({ "cells": 5 }),
        serde_json::json!({ "cells": [[0], 5] }),
        serde_json::json!({ "cells": "{}" }),
        serde_json::json!({ "cells": {} }),
        serde_json::json!({ "cells": [[0], { "steps": [0] }] }),
    ] {
        assert!(build(config.clone()).is_err(), "{config}");
    }
    let nulls = serde_json::json!({ "cells": null, "mode": null, "wait_for_cycle_end": null });
    let built = build(nulls).unwrap();
    let surface = built.control_surface.unwrap();
    for bank in ["{}", "[[0], {}]", "[[0], 5]"] {
        assert!(surface.set_control("cells", bank.into()).is_err(), "{bank}");
    }
}

#[test]
fn settings_of_the_wrong_kind_are_ignored_with_a_warning() {
    let config = serde_json::json!({
        "cells": [[0]], "mode": 1, "wait_for_cycle_end": "true", "follow_cell_length": 1
    });
    let (built, warnings) = collected(|| CellSequencerFactory.build(44_100, &config).unwrap());
    let surface = built.control_surface.unwrap();
    assert_eq!(surface.get_control("mode").unwrap(), "loop".into());
    for key in ["wait_for_cycle_end", "follow_cell_length"] {
        assert_eq!(surface.get_control(key).unwrap(), ControlValue::Bool(false));
    }
    let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
    for key in ["mode", "wait_for_cycle_end", "follow_cell_length"] {
        let named = format!("config '{key}' expects");
        assert!(warnings.iter().any(|w| w.contains(&named)), "{warnings:?}");
    }
}

/// A config is also read before its assets are resolved, to learn a
/// module's controls: cells still in their asset build, empty.
#[test]
fn unresolved_asset_references_are_empty_cells() {
    let reference = serde_json::json!({ "$asset": "score", "path": "/cells" });
    for (cells, count) in [
        (reference.clone(), 0.0),
        (serde_json::json!([reference]), 1.0),
    ] {
        let config = serde_json::json!({ "cells": cells });
        let built = CellSequencerFactory.build(44_100, &config).unwrap();
        let surface = built.control_surface.unwrap();
        let shown = surface.get_control("cell_count").unwrap();
        assert_eq!(shown.as_number().unwrap(), count);
    }
}
