//! A development instance's `voice_count` plays that many voices of it,
//! and sounds as the same voices wired by hand: a `divisi` giving out the
//! notes, the voices, and a mixer at unity summing them.
//!
//! The voice is the bundled pad (`tests/fixtures/voices/pad_voice.json`, a
//! copy of `fugue.instruments.pad` 2026.10.3), written inline so no package
//! resolves. Each written piece is compared with its hand-wired twin on the
//! same build, so a change to how a module sounds moves both alike.

mod development_voices_support;

use development_voices_support::*;
use fugue::ControlValue;
use serde_json::json;

#[test]
fn an_eight_voice_pad_sounds_as_the_hand_wired_one() {
    let mut written = engine(&written(8, json!({ "warmth": 1200 }), &[]));
    let mut hand = engine(&hand_wired(8, json!({ "warmth": 1200 }), &[]));
    let (written, hand) = (render(&mut written, 6.0), render(&mut hand, 6.0));
    assert!(peak(&hand) > 0.01, "the pad sounds");
    assert_matches(&written, &hand);
}

#[test]
fn every_voice_count_from_one_to_sixteen_matches_its_twin() {
    for voices in [1, 3, 16] {
        let mut written = engine(&written(voices, json!({}), &[]));
        let mut hand = engine(&hand_wired(voices, json!({}), &[]));
        assert_matches(&render(&mut written, 2.0), &render(&mut hand, 2.0));
    }
}

#[test]
fn a_control_lists_once_and_reaches_every_voice() {
    let mut written = engine(&written(8, json!({}), &[]));
    let mut hand = engine(&hand_wired(8, json!({}), &[]));
    let listed = written.list_controls(Some("pad")).unwrap();
    let keys: Vec<&str> = listed[0].1.iter().map(|meta| meta.key.as_str()).collect();
    assert_eq!(keys, ["attack", "release", "warmth", "motion"]);

    let (mut a, mut b) = (render(&mut written, 1.0), render(&mut hand, 1.0));
    let warmth = ControlValue::Number(600.0);
    written
        .perform_control("pad", "warmth", warmth.clone())
        .unwrap();
    for v in 0..8 {
        hand.perform_control(&format!("pad{v}"), "warmth", warmth.clone())
            .unwrap();
    }
    assert_eq!(written.get_control("pad", "warmth").unwrap(), warmth);
    a.extend(render(&mut written, 4.0));
    b.extend(render(&mut hand, 4.0));
    assert_matches(&a, &b);
}

#[test]
fn a_mapped_control_maps_once_per_voice() {
    // `brightness` 0..1 reaches the filter's cutoff over 300..3000.
    let mapped = [json!({
        "name": "brightness", "module": "filter", "control": "cutoff",
        "range": [0.0, 1.0], "target_range": [300.0, 3000.0]
    })];
    let unmoved = render(&mut engine(&written(8, json!({}), &mapped)), 5.0);
    let mut written = engine(&written(8, json!({}), &mapped));
    let mut hand = engine(&hand_wired(8, json!({}), &mapped));
    let (mut a, mut b) = (render(&mut written, 1.0), render(&mut hand, 1.0));
    let value = ControlValue::Number(0.25);
    written
        .perform_control("pad", "brightness", value.clone())
        .unwrap();
    for v in 0..8 {
        hand.perform_control(&format!("pad{v}"), "brightness", value.clone())
            .unwrap();
    }
    // Read and written in the name's own terms.
    assert_eq!(written.get_control("pad", "brightness").unwrap(), value);
    a.extend(render(&mut written, 4.0));
    b.extend(render(&mut hand, 4.0));
    assert_matches(&a, &b);
    assert!(differs(&a, &unmoved), "the write is heard");
}

#[test]
fn reuse_pitch_passes_to_the_allocator() {
    // C4, E4 and C4 again while the first still rings, on four voices.
    let strikes = |reuse: Option<bool>, written_form: bool| {
        let mut config = json!({});
        if let Some(reuse) = reuse {
            config["reuse_pitch"] = json!(reuse);
        }
        let document = match written_form {
            true => strikes_written(4, config),
            false => strikes_hand_wired(4, config),
        };
        render(&mut engine(&document), 4.0)
    };
    let reused = strikes(Some(true), true);
    assert_matches(&reused, &strikes(Some(true), false));
    let fresh = strikes(None, true);
    assert_matches(&fresh, &strikes(None, false));
    assert_matches(&strikes(Some(false), true), &fresh);
    assert!(differs(&reused, &fresh), "reuse_pitch is heard");
}

#[test]
fn a_starting_value_a_voice_refuses_is_said_once_as_the_instance_s() {
    let engine = engine(&written(8, json!({ "warmth": "bright" }), &[]));
    let warnings = engine.load_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("module 'pad': "), "{}", warnings[0]);
    assert!(!names_generated(&warnings[0]), "{}", warnings[0]);
}

#[test]
fn the_instance_is_one_module_everywhere() {
    let engine = engine(&written(8, json!({ "warmth": 1200 }), &[]));
    let modules: Vec<String> = engine.list_modules().into_iter().map(|m| m.id).collect();
    assert_eq!(modules, ["clock", "seq", "pad", "mix", "dac"]);
    let controls = format!("{:?}", engine.list_controls(None).unwrap());
    assert!(!names_generated(&controls), "{controls}");
    let document = engine.document().unwrap().to_json().unwrap();
    assert!(!names_generated(&document), "{document}");
    assert!(document.contains("\"voice_count\": 8"), "{document}");
}

#[test]
fn a_count_change_is_one_instance_s_config_change() {
    let mut engine = engine(&written(8, json!({ "warmth": 1200 }), &[]));
    render(&mut engine, 0.5);
    let sixteen: fugue::Invention =
        serde_json::from_value(written(16, json!({ "warmth": 1200 }), &[])).unwrap();
    // Never a change to the piece's developments, so a timed reload may
    // carry it.
    engine
        .plan_reload(sixteen.clone())
        .expect("a timed reload plans it");
    let reloaded = engine.reload(sixteen).expect("reloads");
    assert_eq!(reloaded.report.swapped, ["pad"]);
    assert!(reloaded.report.added.is_empty() && reloaded.report.removed.is_empty());
    assert_eq!(
        engine.get_control("pad", "warmth").unwrap(),
        ControlValue::Number(1200.0)
    );
    // A change to a control alone is written, never rebuilt.
    let warmer: fugue::Invention =
        serde_json::from_value(written(16, json!({ "warmth": 900 }), &[])).unwrap();
    let reloaded = engine.reload(warmer).expect("reloads");
    assert!(reloaded.report.swapped.is_empty(), "{:?}", reloaded.report);
    assert_eq!(
        engine.get_control("pad", "warmth").unwrap(),
        ControlValue::Number(900.0)
    );
}

#[test]
fn a_payload_control_is_refused_as_the_instance_s_naming_no_voice() {
    // The pad's voice with a melody whose scale it exposes: a payload
    // reaches one inner control only, so several voices cannot share it.
    let mut voice = pad_voice(&[json!({ "name": "scale", "module": "mel", "control": "degrees" })]);
    let modules = voice["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "mel", "type": "melody" }));
    let piece = |voices: usize| {
        json!({ "version": "1.0.0",
                "developments": [{ "name": "pad", "definition": voice.clone() }],
                "modules": [{ "id": "pad", "type": "pad", "config": { "voice_count": voices } }],
                "connections": [] })
    };
    // One voice holds the payload whole.
    engine(&piece(1));
    let mut engine = fugue::RenderEngine::new(RATE);
    let refused = engine
        .load_json(&piece(4).to_string())
        .expect_err("four voices cannot share a payload")
        .to_string();
    assert!(
        refused.contains("control 'scale' carries a payload"),
        "{refused}"
    );
    assert!(!refused.contains("voice0."), "{refused}");
    assert!(!names_generated(&refused), "{refused}");
}
