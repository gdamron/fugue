//! What schedules and tempo maps read as, and what they refuse.

use super::*;

#[test]
fn parsing_rejects_bad_entries() {
    let err = parse_schedule_json(
        r#"[{ "at_step": 0, "module": "m", "control": "c", "value": 0.1, "ramp_steps": 0 }]"#,
    )
    .unwrap_err();
    assert!(err.contains("at least 1"), "{}", err);

    let err = parse_schedule_json(
        r#"[{ "at_step": 0, "module": "m", "control": "c", "value": true, "ramp_steps": 2 }]"#,
    )
    .unwrap_err();
    assert!(err.contains("numeric"), "{}", err);

    let err =
        parse_schedule_json(r#"[{ "at_step": 0, "module": "m", "value": 0.1 }]"#).unwrap_err();
    assert!(err.contains("invalid schedule"), "{}", err);

    let err = parse_schedule_json(
        r#"[{ "at_step": 0, "module": "m", "control": "c", "value": "loud" }]"#,
    )
    .unwrap_err();
    assert!(err.contains("invalid schedule"), "{}", err);
}

#[test]
fn step_counts_accept_whole_floats_and_refuse_fractions() {
    let entries = parse_schedule_json(
        r#"[{ "at_step": 4.0, "module": "m", "control": "c", "value": 0.5, "ramp_steps": 2.0 }]"#,
    )
    .unwrap();
    assert_eq!((entries[0].at_step, entries[0].ramp_steps), (4, Some(2)));

    for json in [
        r#"[{ "at_step": 4.5, "module": "m", "control": "c", "value": 0.5 }]"#,
        r#"[{ "at_step": 4, "module": "m", "control": "c", "value": 0.5, "ramp_steps": 1.5 }]"#,
        r#"[{ "at_step": -1, "module": "m", "control": "c", "value": 0.5 }]"#,
    ] {
        let err = parse_schedule_json(json).unwrap_err();
        assert!(err.contains("expects a whole number"), "{}", err);
    }
}

#[test]
fn parsing_refuses_the_old_entry_names() {
    for json in [
        r#"[{ "at": 0, "module": "m", "control": "c", "value": 0.5 }]"#,
        r#"[{ "at_step": 0, "module": "m", "control": "c", "value": 0.5, "ramp": 2 }]"#,
    ] {
        let err = parse_schedule_json(json).unwrap_err();
        assert!(err.contains("invalid schedule"), "{}", err);
    }
}

#[test]
fn parsing_refuses_numbers_too_large_for_f32() {
    // JSON has no NaN or infinity, but 1e39 overflows an f32 to infinity,
    // which the audio thread would hand straight to the target's setter.
    for value in ["1e39", "-1e39"] {
        let json =
            format!(r#"[{{ "at_step": 2, "module": "m", "control": "c", "value": {value} }}]"#);
        let err = parse_schedule_json(&json).unwrap_err();
        assert!(
            err.contains("control 'm.c' expects a finite number"),
            "{}",
            err
        );
        let array: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(
            parse_schedule(&array).is_err(),
            "config form is refused too"
        );
    }

    // Finite extremes still parse.
    let json = format!(
        r#"[{{ "at_step": 0, "module": "m", "control": "c", "value": {} }}]"#,
        f32::MAX
    );
    assert!(parse_schedule_json(&json).is_ok());
}

#[test]
fn a_config_schedule_given_as_json_text_parses_like_the_array() {
    // The `schedule` control takes JSON text, and an authored control write
    // records that text in the config, so the config must build from it.
    let array = serde_json::json!([
        { "at_step": 4, "module": "mixer", "control": "level.0", "value": 0.5, "ramp_steps": 2 }
    ]);
    let text = serde_json::Value::String(array.to_string());
    assert_eq!(
        parse_schedule(&text).unwrap(),
        parse_schedule(&array).unwrap()
    );
    assert!(parse_schedule(&serde_json::json!("[]")).unwrap().is_empty());

    let err = parse_schedule(&serde_json::json!("not json")).unwrap_err();
    assert!(err.contains("invalid schedule"), "{}", err);
}

#[test]
fn tempo_map_glides_with_ramp_steps_and_refuses_ramp() {
    let points = serde_json::json!([{ "at_step": 0, "bpm": 60.0 }, { "at_step": 8, "bpm": 40.0, "ramp_steps": 4.0 }]);
    let entries = compile_tempo_map(&points, "clock", "bpm", 2.0).unwrap();
    assert_eq!(entries[1].ramp_steps, Some(4));
    assert_eq!(entries[1].value, ScheduleValue::Number(80.0));

    let old = serde_json::json!([{ "at_step": 8, "bpm": 40.0, "ramp": 4 }]);
    let err = compile_tempo_map(&old, "clock", "bpm", 1.0).unwrap_err();
    assert!(err.contains("unknown field `ramp`"), "{err}");
}
