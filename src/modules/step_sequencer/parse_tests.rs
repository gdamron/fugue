//! How steps and patterns read from JSON, and what they refuse.

use super::tests::surface_of;
use super::*;
use crate::invention::load_warnings::collected;

#[test]
fn test_parse_step_formats() {
    // Object with note and gate
    let step = parse_step(&serde_json::json!({"note": 5, "gate_length": 0.8})).unwrap();
    assert_eq!(step.note, Some(5));
    assert_eq!(step.gate_length, Some(0.8));
    assert!(!step.held);

    // Held continuation
    let step = parse_step(&serde_json::json!({"held": true})).unwrap();
    assert_eq!(step.note, None);
    assert!(step.held);

    // Object with null note (rest)
    let step = parse_step(&serde_json::json!({"note": null})).unwrap();
    assert_eq!(step.note, None);
    assert!(!step.held);

    // Simple integer
    let step = parse_step(&serde_json::json!(7)).unwrap();
    assert_eq!(step.note, Some(7));

    // Null value
    let step = parse_step(&serde_json::Value::Null).unwrap();
    assert_eq!(step.note, None);

    assert!(parse_step(&serde_json::json!({"held": true, "note": 0})).is_err());
    assert!(parse_step(&serde_json::json!({"held": true, "gate_length": 1.0})).is_err());
    assert!(parse_step(&serde_json::json!({"held": "yes"})).is_err());
}

#[test]
fn test_step_serializes_held_without_note_field() {
    let value = serde_json::to_value(Step::held()).unwrap();
    assert_eq!(value, serde_json::json!({"held": true}));
}

#[test]
fn test_parse_step_grace_formats() {
    let step = parse_step(&serde_json::json!({"note": 10, "grace": [-2]})).unwrap();
    assert_eq!(step.note, Some(10));
    assert_eq!(step.grace.iter().collect::<Vec<_>>(), vec![-2]);

    // Absent, null, and empty arrays all mean "no graces".
    for value in [
        serde_json::json!({"note": 10}),
        serde_json::json!({"note": 10, "grace": null}),
        serde_json::json!({"note": 10, "grace": []}),
    ] {
        assert!(parse_step(&value).unwrap().grace.is_empty());
    }

    assert!(parse_step(&serde_json::json!({"note": null, "grace": [5]})).is_err());
    assert!(parse_step(&serde_json::json!({"note": 0, "grace": [1, 2, 3, 4, 5]})).is_err());
    assert!(parse_step(&serde_json::json!({"note": 0, "grace": "fast"})).is_err());
    assert!(parse_step(&serde_json::json!({"note": 0, "grace": [900]})).is_err());
    assert!(parse_step(&serde_json::json!({"held": true, "grace": [5]})).is_err());
}

#[test]
fn test_step_grace_serde_round_trip() {
    let step = Step::note_with_grace(10, &[-2, 3]);
    let value = serde_json::to_value(&step).unwrap();
    assert_eq!(value, serde_json::json!({"note": 10, "grace": [-2, 3]}));

    let parsed: Step = serde_json::from_value(value).unwrap();
    assert_eq!(parsed.note, Some(10));
    assert_eq!(parsed.grace, step.grace);

    // A step without graces writes no `grace`.
    let value = serde_json::to_value(Step::note(5)).unwrap();
    assert_eq!(value, serde_json::json!({"note": 5}));
}

fn pattern_of(config: serde_json::Value) -> Result<Vec<Step>, String> {
    let built = StepSequencerFactory
        .build(44_100, &config)
        .map_err(|error| error.to_string())?;
    let pattern = built.control_surface.unwrap().get_control("pattern")?;
    parse::written_pattern(pattern.as_string()?).map_err(|error| error.to_string())
}

#[test]
fn pattern_numbers_read_whole_floats_as_written() {
    let pattern = pattern_of(serde_json::json!({
        "pattern": [{ "note": 2.0, "grace": [-1.0] }, 4.0, { "note": -3, "gate_length": 2 }]
    }))
    .unwrap();
    assert_eq!(pattern[0].note, Some(2));
    assert_eq!(pattern[0].grace.iter().collect::<Vec<_>>(), vec![-1]);
    assert_eq!(pattern[1].note, Some(4));
    // Gate and velocity stay clamped to 0..=1.
    assert_eq!(
        (pattern[2].note, pattern[2].gate_length),
        (Some(-3), Some(1.0))
    );
}

#[test]
fn pattern_numbers_are_refused_with_their_path() {
    let refused = |pattern: serde_json::Value| {
        pattern_of(serde_json::json!({ "pattern": pattern })).unwrap_err()
    };
    let note = "expects a whole number from -128 to 127";
    assert_eq!(
        refused(serde_json::json!([0, { "note": 2.5 }])),
        format!("step_sequencer config 'pattern[1].note' {note}, got 2.5")
    );
    assert!(refused(serde_json::json!([{ "note": 300 }])).contains("'pattern[0].note'"));
    assert!(refused(serde_json::json!([{ "note": "C4" }])).contains("'pattern[0].note'"));
    assert_eq!(
        refused(serde_json::json!([7.5])),
        format!("step_sequencer config 'pattern[0]' {note}, got 7.5")
    );
    assert!(
        refused(serde_json::json!([{ "note": 0, "grace": [1, 1.5] }]))
            .contains("'pattern[0].grace[1]' expects a whole number")
    );
    for field in ["gate_length", "velocity"] {
        let error = refused(serde_json::json!([{ "note": 0, field: 1e39 }]));
        assert!(
            error.contains(&format!("'pattern[0].{field}' expects a finite number")),
            "{error}"
        );
    }
    // The JSON text a written `pattern` control records is refused the same way.
    let config = serde_json::json!({ "pattern": r#"[{"note": 0.5}]"# });
    assert!(pattern_of(config)
        .unwrap_err()
        .contains("'pattern[0].note'"));
}

#[test]
fn pattern_reads_as_an_array_or_as_the_json_text_of_one() {
    let array = pattern_of(serde_json::json!({ "pattern": [{ "note": 0 }, null, 7] })).unwrap();
    let text = pattern_of(serde_json::json!({ "pattern": r#"[{"note": 0}, null, 7]"# })).unwrap();
    assert_eq!(array, [Step::note(0), Step::rest(), Step::note(7)]);
    assert_eq!(array, text);
}

#[test]
fn the_pattern_control_reads_step_numbers_by_the_same_rules() {
    let surface = surface_of(serde_json::json!({}));
    let write = |json: &str| surface.set_control("pattern", json.into());
    write(r#"[{"note": 2.0}, 3.0]"#).unwrap();
    let pattern = surface.get_control("pattern").unwrap();
    let pattern = parse::written_pattern(pattern.as_string().unwrap()).unwrap();
    let notes: Vec<_> = pattern.iter().map(|step| step.note).collect();
    assert_eq!(notes, vec![Some(2), Some(3)]);
    let error = write(r#"[{"note": 2.5}]"#).unwrap_err();
    assert!(
        error.contains("'pattern[0].note' expects a whole number"),
        "{error}"
    );
}

#[test]
fn steps_refuse_unknown_fields() {
    // Dropping `amplitude` silently would lose the step's level.
    let error = parse_step(&serde_json::json!({"note": 0, "amplitude": 0.5})).unwrap_err();
    assert!(
        error.to_string().contains("unknown step field 'amplitude'"),
        "{error}"
    );
    let step = parse_step(&serde_json::json!({"note": 0, "velocity": 0.5})).unwrap();
    assert_eq!(step.velocity, Some(0.5));
}

/// A document saved with a pattern too long to play still loads.
#[test]
fn a_long_pattern_is_cut_with_a_warning_in_a_config_and_refused_in_a_write() {
    let surface = surface_of(serde_json::json!({}));
    for (steps, fits) in [(64, true), (65, false)] {
        let pattern = serde_json::json!((0..steps).collect::<Vec<_>>());
        let text = pattern.to_string();
        let written = surface.set_control("pattern", text.clone().into());
        assert_eq!(written.is_ok(), fits, "{steps} steps written");
        for configured in [pattern, text.into()] {
            let config = serde_json::json!({ "pattern": configured });
            let (pattern, warnings) = collected(|| pattern_of(config).unwrap());
            let notes: Vec<_> = pattern.iter().filter_map(|step| step.note).collect();
            assert_eq!(notes, (0..64).collect::<Vec<i8>>());
            assert_eq!(warnings.is_empty(), fits, "{steps} steps configured");
            for warning in warnings {
                let warning = warning.to_string();
                for part in ["65 steps", "first 64", "1024"] {
                    assert!(warning.contains(part), "{warning}");
                }
            }
        }
    }
}

#[test]
fn a_pattern_that_is_not_an_array_is_refused() {
    let surface = surface_of(serde_json::json!({}));
    assert!(surface.set_control("pattern", "{}".into()).is_err());
    for pattern in [
        serde_json::json!(5),
        serde_json::json!({}),
        serde_json::json!({ "steps": [0] }),
        serde_json::json!("{}"),
    ] {
        let refusal = pattern_of(serde_json::json!({ "pattern": pattern })).unwrap_err();
        assert_eq!(refusal, "pattern must be an array of steps");
    }
}

/// A config is also read before its assets are resolved, to learn a
/// module's controls: a pattern still in its asset builds, with no steps.
#[test]
fn an_unresolved_asset_reference_is_an_empty_pattern() {
    let reference = serde_json::json!({ "$asset": "score", "path": "/pattern" });
    assert!(pattern_of(serde_json::json!({ "pattern": reference }))
        .unwrap()
        .is_empty());
}

#[test]
fn a_choice_names_its_options_whether_refused_or_ignored() {
    for (key, options) in [
        ("mode", ["loop", "one_shot"]),
        ("grace_placement", ["before", "on_beat"]),
    ] {
        let load = |value: serde_json::Value| {
            collected(|| pattern_of(serde_json::json!({ key: value })).err())
        };
        assert_eq!(load(serde_json::Value::Null), (None, vec![]));
        let (refusal, _) = load("bounce".into());
        let refusal = refusal.unwrap();
        let (accepted, warnings) = load(1.into());
        assert_eq!(accepted, None);
        let ignored = warnings[0].to_string();
        for option in options {
            assert!(refusal.contains(option), "{refusal}");
            assert!(ignored.contains(option), "{ignored}");
        }
    }
}
