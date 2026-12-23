//! Which notes a range holds, and how far a range may reach.

use super::*;

#[test]
fn a_note_counts_in_the_bar_it_starts_in() {
    // One note held from step 0 for 20 sixteenths, still sounding in bar 1,
    // and a new one on step 20 (beat 5).
    let mut cell = vec![json!({ "note": null }); 64];
    cell[0] = json!({ "note": 0 });
    for step in cell.iter_mut().take(20).skip(1) {
        *step = json!({ "held": true });
    }
    cell[20] = json!({ "note": 4 });
    cell[21] = json!({ "held": true });
    let held = piece(120.0, None, &[cell_lane("a", cell.into(), "beat_x4")], &[]);
    let bar_one = answer(&held, json!({ "bars": 1, "start_bar": 1 }));
    let listed = notes(&bar_one);
    assert_eq!(
        listed
            .iter()
            .map(|n| n["pitch"].clone())
            .collect::<Vec<_>>(),
        [json!(64)]
    );
    assert!((listed[0]["start_beats"].as_f64().unwrap() - 5.0).abs() < 0.1);
    // Beat 5 is at 2.5 s; allow a block and a half.
    let block = 1024.0 / f64::from(SAMPLE_RATE);
    assert!((listed[0]["start_seconds"].as_f64().unwrap() - 2.5).abs() < block * 1.5);
}

/// A note still sounding a bar past the range has no end.
#[test]
fn a_note_has_an_end_when_it_ends_within_a_bar_of_the_range() {
    let mut long = vec![json!({ "held": true }); 64];
    long[0] = json!({ "note": 0 });
    for step in long.iter_mut().skip(40) {
        *step = json!({ "note": null });
    }
    long[44] = json!({ "note": 5 });
    let mut short = vec![json!({ "note": null }); 64];
    short[0] = json!({ "note": 7 });
    for step in short.iter_mut().take(6).skip(1) {
        *step = json!({ "held": true });
    }
    let lanes = [
        cell_lane("long", long.into(), "beat_x4"),
        cell_lane("short", short.into(), "beat_x4"),
    ];
    let durations = notes(&answer(
        &piece(120.0, None, &lanes, &[]),
        json!({ "bars": 1 }),
    ));
    let lane = |id: &str| {
        durations
            .iter()
            .filter(|n| n["module_id"] == id)
            .cloned()
            .collect::<Vec<_>>()
    };
    let (held_on, brief) = (lane("long"), lane("short"));
    assert_eq!(held_on.len(), 1);
    assert!(held_on[0]["end_beats"].is_null() && held_on[0]["end_seconds"].is_null());
    assert_eq!(brief.len(), 1);
    let length =
        brief[0]["end_beats"].as_f64().unwrap() - brief[0]["start_beats"].as_f64().unwrap();
    assert!((length - 1.5).abs() < 0.3, "{length}");
    assert!(
        brief[0]["end_seconds"].as_f64().unwrap() > brief[0]["start_seconds"].as_f64().unwrap()
    );
}

#[test]
fn bars_follow_the_clocks_meter() {
    let mut first = vec![json!({ "note": null }); 16];
    first[0] = json!({ "note": 0 });
    let triple = piece(
        120.0,
        Some(3.0),
        &[cell_lane("a", first.into(), "beat")],
        &[],
    );
    let range = &answer(&triple, json!({ "bars": 2, "start_bar": 1 }))["range"];
    assert_eq!(range["beats_per_bar"], 3.0);
    assert!((range["start_seconds"].as_f64().unwrap() - 1.5).abs() < 2e-3);
    assert!((range["end_seconds"].as_f64().unwrap() - 4.5).abs() < 2e-3);
}

#[test]
fn a_note_carries_its_velocity() {
    let mut soft = vec![json!({ "note": null }); 16];
    soft[0] = json!({ "note": 0, "velocity": 0.25 });
    soft[2] = json!({ "note": 2 });
    let velocities = notes(&answer(
        &piece(120.0, None, &[cell_lane("v", soft.into(), "beat")], &[]),
        json!({ "bars": 1 }),
    ));
    assert_eq!(velocities.len(), 2);
    assert!((velocities[0]["velocity"].as_f64().unwrap() - 0.25).abs() < 0.02);
    assert!((velocities[1]["velocity"].as_f64().unwrap() - 1.0).abs() < 0.02);
}

#[test]
fn limits_are_exact_at_their_edges() {
    let error = raw(&bass(&[]), json!({ "bars": 65 })).unwrap_err();
    assert!(
        error.contains("bars is 65; the largest allowed is 64"),
        "{error}"
    );
    let widest = answer(&bass(&[]), json!({ "bars": 64 }));
    assert_eq!(widest["range"]["bars"], 64);
    assert_eq!(
        widest["limits"],
        json!({ "max_bars": 64, "max_frames": 300 * 44_100 })
    );
    let at_48k: Value = serde_json::from_str(
        &NotePreview::run(&bass(&[]).to_string(), r#"{"bars":1}"#, 48_000).unwrap(),
    )
    .unwrap();
    assert_eq!(
        at_48k["limits"],
        json!({ "max_bars": 64, "max_frames": 300 * 48_000 })
    );

    let at_48k = NotePreview::run(
        &bass(&[]).to_string(),
        r#"{"bars":64,"start_bar":90}"#,
        48_000,
    )
    .unwrap_err();
    assert!(at_48k.contains(
        "the range needs 14880000 frames (310 seconds at 48000 Hz); the largest allowed is 14400000 frames (300 seconds)"
    ), "{at_48k}");
    // (85 + 64 + 1 bars) x 2 s is exactly 300 s.
    let edge = answer(&bass(&[]), json!({ "bars": 64, "start_bar": 85 }));
    assert_eq!(edge["range"]["start_bar"], 85);
    assert_eq!(edge["limit_reached"], false);
}

#[test]
fn one_module_that_plays_nothing_answers_empty_and_an_unknown_one_is_named() {
    let quiet = answer(&bass(&[]), json!({ "bars": 8, "module_id": "seq_osc" }));
    assert_eq!(quiet["notes"], json!([]));
    let error = raw(
        &bass(&[]),
        json!({ "bars": 8, "module_id": "no_such_voice" }),
    )
    .unwrap_err();
    assert!(error.contains("no_such_voice"), "{error}");
}
