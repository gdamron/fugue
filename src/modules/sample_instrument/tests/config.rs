//! What the config takes and refuses.

use super::*;

#[test]
fn test_null_config_builds_empty_instrument() {
    // Module type discovery constructs every registered type with a null
    // config, so an empty instrument must build and describe itself.
    let result = SampleInstrumentFactory
        .build(44_100, &serde_json::Value::Null)
        .unwrap();
    let surface = result.control_surface.unwrap();
    let keys: Vec<String> = surface
        .controls()
        .into_iter()
        .map(|meta| meta.key)
        .collect();
    assert_eq!(keys, ["release", "note_on", "note_off", "groups"]);
}

#[test]
fn test_config_validation_errors() {
    let wav = write_level_wav(0.5, 8);
    let wav_str = wav.to_str().unwrap();

    let cases = [
        (
            serde_json::json!({ "zones": [{ "asset": wav_str }] }),
            "'root_note' must be a MIDI note number",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 200, "asset": wav_str }] }),
            "'zones[0].root_note' expects a whole number from 0 to 127, got 200",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60 }] }),
            "missing 'asset'",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60, "key_range": [60], "asset": wav_str }] }),
            "'key_range' must be [low, high]",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60, "key_range": [70, 60], "asset": wav_str }] }),
            "low exceeds high",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60, "asset": wav_str, "level": "loud" }] }),
            "'zones[0].level' expects a finite number, got \"loud\"",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60, "asset": wav_str,
                "loop": { "start_frames": 6, "end_frames": 2 } }] }),
            "end_frames must be greater than start_frames",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60, "asset": wav_str,
                "loop": { "start_frames": 2, "end_frames": 400 } }] }),
            "past the end of the sample",
        ),
        (
            serde_json::json!({ "zones": [{ "root_note": 60, "asset": wav_str,
                "loop": { "start_frames": 2, "end_frames": 6, "crossfade_frames": 4 } }] }),
            "crossfade_frames must not exceed start_frames",
        ),
        (
            serde_json::json!({ "zones": {} }),
            "'zones' must be an array",
        ),
        (
            serde_json::json!({ "voice_count": 0 }),
            "'voice_count' expects a whole number from 1 to",
        ),
        (
            serde_json::json!({ "voice_count": 99 }),
            "'voice_count' expects a whole number from 1 to",
        ),
    ];

    for (config, expected) in cases {
        let err = SampleInstrumentFactory
            .build(44_100, &config)
            .err()
            .unwrap_or_else(|| panic!("expected error for {config}"))
            .to_string();
        assert!(err.contains(expected), "{config}: {err}");
    }

    let _ = std::fs::remove_file(wav);
}

#[test]
fn zone_numbers_read_whole_floats_and_are_refused_with_their_path() {
    let wav = write_level_wav(0.5, 8);
    let zone = |fields: serde_json::Value| {
        let mut zone = serde_json::json!({ "asset": wav.to_str().unwrap() });
        zone.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let config = serde_json::json!({ "zones": [zone] });
        SampleInstrumentFactory
            .build(44_100, &config)
            .map(|built| built.control_surface.unwrap())
            .map_err(|error| error.to_string())
    };
    let surface = zone(serde_json::json!({
        "root_note": 60.0, "key_range": [48.0, 72], "level": 0.5,
        "loop": { "start_frames": 2.0, "end_frames": 6, "crossfade_frames": 1.0 }
    }))
    .unwrap();
    assert_eq!(
        surface.get_control("root_note.0"),
        Ok(ControlValue::Number(60.0))
    );

    let cases = [
        (
            serde_json::json!({ "root_note": 60.5 }),
            "'zones[0].root_note' expects a whole",
        ),
        (
            serde_json::json!({ "root_note": 60, "key_range": [48, 72.5] }),
            "'zones[0].key_range[1]' expects a whole number from 0 to 127",
        ),
        (
            serde_json::json!({ "root_note": 60, "level": 1e39 }),
            "'zones[0].level' expects a finite number, got 1e39",
        ),
        (
            serde_json::json!({ "root_note": 60, "loop": { "start_frames": 2.5, "end_frames": 6 } }),
            "'zones[0].loop.start_frames' expects a whole number",
        ),
    ];
    for (fields, expected) in cases {
        let error = zone(fields.clone()).err().unwrap();
        assert!(
            error.starts_with("sample_instrument config ") && error.contains(expected),
            "{fields}: {error}"
        );
    }
    let _ = std::fs::remove_file(wav);
}

#[test]
fn the_retired_spellings_are_refused() {
    let wav = write_level_wav(0.5, 8);
    let asset = wav.to_str().unwrap();
    let registry = crate::ModuleRegistry::default();
    let build = |config: serde_json::Value| {
        registry
            .build("sample_instrument", 44_100, &config)
            .map(|built| built.control_surface.unwrap())
            .map_err(|error| error.to_string())
    };
    let zone = serde_json::json!({ "root_note": 60, "asset": asset });

    for (field, value) in [("root", 60.0), ("gain", 0.5)] {
        let mut old = zone.clone();
        old[field] = value.into();
        let error = build(serde_json::json!({ "zones": [old] })).err().unwrap();
        assert!(
            error.contains(&format!(
                "zones[0] has no field '{field}'; it takes root_note, key_range, velocity_range, asset, level, loop"
            )),
            "{error}"
        );
    }
    for key in ["voices", "gain.0", "root.0"] {
        let error = build(serde_json::json!({ "zones": [zone], key: 2 }))
            .err()
            .unwrap();
        assert!(error.contains(&format!("has no key '{key}'")), "{error}");
    }

    let surface = build(serde_json::json!({ "zones": [zone], "voice_count": 2 })).unwrap();
    assert!(surface.set_control("gain.0", 0.5.into()).is_err());
    assert!(surface.get_control("root.0").is_err());
    let keys: Vec<String> = surface
        .controls()
        .into_iter()
        .map(|meta| meta.key)
        .collect();
    assert_eq!(
        keys,
        [
            "release",
            "note_on",
            "note_off",
            "root_note.0",
            "asset.0",
            "level.0",
            "groups"
        ]
    );
    let _ = std::fs::remove_file(wav);
}
