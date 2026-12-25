//! A replayed timed edit plays what live played around it: the step of a
//! scheduler it removes on that step, the values a batch set on a module
//! it built, and the clock latch of an edit taken on its beat.

use crate::invention::render::edit_tests::{document, step_sample};
use crate::rpc::{ControlTiming, ControlWhen, EditWhen, RequestState, StructuralEdit};
use crate::{ControlValue, ControlWrite, LoggedSetting, RenderEngine, RequestLog};

use super::test_support::{first_difference, offline, Session, BLOCK};
use crate::test_support::edits::{add, connect, remove, set};

/// A live session of the scheduler document, `batch` queued `when` after
/// `blocks.0`, for `blocks.1` more: the exported log and what played.
fn session(
    batch: &[StructuralEdit],
    when: &EditWhen,
    blocks: (usize, usize),
) -> (RequestLog, Vec<f32>) {
    let mut session = Session::start(&document(0));
    session.play(blocks.0);
    session.running.apply_edits_at(batch, when, None).unwrap();
    session.play(blocks.1);
    session.finish()
}

/// Replays `log` over the document as loaded, asserting it renders what
/// `played` sent the device, bit for bit; returns the engine.
fn replayed(log: &RequestLog, played: &[f32]) -> RenderEngine {
    let (engine, replayed) = offline(&document(0), Some(log), played);
    assert_eq!(engine.replay_refused(), 0);
    assert_eq!(first_difference(played, &replayed), None);
    engine
}

/// A timed reload that narrows a control of a module playing on and one of
/// a module it adds, then one that lifts the first.
#[test]
fn a_replayed_reload_narrows_what_it_did_live() {
    let ranged = |shown: serde_json::Value| {
        let mut piece: serde_json::Value = serde_json::from_str(&document(0)).unwrap();
        let tone = serde_json::json!({ "id": "tone", "type": "oscillator" });
        piece["modules"].as_array_mut().unwrap().push(tone);
        let wire = serde_json::json!({
            "from": "tone", "from_port": "audio", "to": "dac", "to_port": "audio_right"
        });
        piece["connections"].as_array_mut().unwrap().push(wire);
        piece["shown_controls"] = shown;
        serde_json::from_value::<crate::Invention>(piece).unwrap()
    };
    let level = serde_json::json!({
        "module": "mix", "control": "level.0", "range": { "min": 0.0, "max": 0.25 }
    });
    let pitch = serde_json::json!({
        "module": "tone", "control": "frequency", "range": { "min": 55.0, "max": 110.0 }
    });
    let mut session = Session::start(&document(0));
    for (shown, sample) in [
        (serde_json::json!([level, pitch]), 6_400),
        (serde_json::json!([pitch]), 2 * step_sample() as u64),
    ] {
        let at = EditWhen::AtSample { sample };
        session.running.reload_at(ranged(shown), &at, None).unwrap();
        session.play(sample as usize / BLOCK + 20);
    }
    let level = session.running.get_control("mix", "level.0").unwrap();
    assert_eq!(
        level,
        ControlValue::Number(0.25),
        "lifting it writes nothing"
    );
    let (log, played) = session.finish();
    assert!(log.is_exact(), "{log:#?}");
    assert_eq!(log.timed_edits[0].built[0].ranges.len(), 1);
    assert_eq!(log.timed_edits[0].ranges.len(), 1);
    assert_eq!(log.timed_edits[1].ranges[0].range, None);
    let engine = replayed(&log, &played);
    let pitch = engine.get_control("tone", "frequency").unwrap();
    assert_eq!(pitch, ControlValue::Number(110.0));
}

/// A timed reload that moves a value and its range together plays the value
/// within the new range, not the old one's edge, live and replayed.
#[test]
fn a_replayed_reload_writes_its_values_within_its_own_ranges() {
    let piece = |level: f64, (min, max): (f64, f64)| {
        let mut piece: serde_json::Value = serde_json::from_str(&document(0)).unwrap();
        let modules = piece["modules"].as_array_mut().unwrap();
        let mix = modules.iter_mut().find(|module| module["id"] == "mix");
        mix.unwrap()["config"]["master"] = serde_json::json!(level);
        piece["shown_controls"] = serde_json::json!([
            { "module": "mix", "control": "master", "range": { "min": min, "max": max } }
        ]);
        serde_json::from_value::<crate::Invention>(piece).unwrap()
    };
    let mut session = Session::start(&document(0));
    for (level, range, sample) in [(0.25, (0.125, 0.5), 6_400), (1.25, (0.75, 1.5), 9_600)] {
        let at = EditWhen::AtSample { sample };
        let reload = session.running.reload_at(piece(level, range), &at, None);
        let id = reload.unwrap().id;
        session.play(6_400 / BLOCK + 20);
        let landed = session.running.request_status(&id).unwrap();
        assert_eq!(landed.state, RequestState::Adopted, "{landed:?}");
        let held = session.running.get_control("mix", "master").unwrap();
        assert_eq!(held, ControlValue::Number(level as f32));
    }
    let (log, played) = session.finish();
    assert!(log.is_exact(), "{log:#?}");
    assert_eq!(log.timed_edits[1].ranges.len(), 1);
    let write = log.requests.last().map(|request| request.key.as_str());
    assert_eq!(write, Some("master"), "written, not rebuilt");
    let engine = replayed(&log, &played);
    let held = engine.get_control("mix", "master").unwrap();
    assert_eq!(held, ControlValue::Number(1.25));
}

/// A write to a development's control applies at once. One due with a
/// reload, before it, is held by the range the reload replaces, whatever it
/// was asked while that was wider, live and replayed.
#[test]
fn a_replayed_write_before_a_reload_is_held_by_the_range_it_replaces() {
    let piece = |range: Option<(f64, f64)>| {
        let mut piece: serde_json::Value = serde_json::from_str(&document(0)).unwrap();
        piece["developments"] = serde_json::json!([{ "name": "box", "definition": {
            "version": "1.0.0",
            "modules": [{ "id": "in", "type": "mixer", "config": { "levels": [0.375] } }],
            "connections": [],
            "inputs": [{ "name": "in", "to": "in", "to_port": "audio.0" }],
            "outputs": [{ "name": "out", "from": "in", "from_port": "audio_left" }],
            "controls": [{ "name": "amount", "module": "in", "control": "level.0" }]
        } }]);
        let it = serde_json::json!({ "id": "it", "type": "box" });
        piece["modules"].as_array_mut().unwrap().push(it);
        for (from, from_port, to, to_port) in [
            ("clock", "beat", "it", "in"),
            ("it", "out", "dac", "audio_right"),
        ] {
            let wire = serde_json::json!({
                "from": from, "from_port": from_port, "to": to, "to_port": to_port
            });
            piece["connections"].as_array_mut().unwrap().push(wire);
        }
        if let Some((min, max)) = range {
            piece["shown_controls"] = serde_json::json!([
                { "module": "it", "control": "amount", "range": { "min": min, "max": max } }
            ]);
        }
        piece
    };
    let loaded = piece(None).to_string();
    let mut session = Session::start(&loaded);
    let write = ControlWrite {
        timing: ControlTiming {
            when: Some(ControlWhen::AtSample { sample: 9_600 }),
            ttl_ms: None,
        },
        ..ControlWrite::new("it", "amount", ControlValue::Number(1.25))
    };
    let _ = session.running.write_controls(&[write]);
    for (range, sample) in [((0.25, 0.5), 6_400), ((0.75, 1.5), 9_600)] {
        let at = EditWhen::AtSample { sample };
        let reload = serde_json::from_value(piece(Some(range))).unwrap();
        let id = session.running.reload_at(reload, &at, None).unwrap().id;
        session.play(6_400 / BLOCK + 20);
        let landed = session.running.request_status(&id).unwrap();
        assert_eq!(landed.state, RequestState::Adopted, "{landed:?}");
    }
    let amount = session.running.get_control("it", "amount").unwrap();
    assert_eq!(amount, ControlValue::Number(0.75));
    let (log, played) = session.finish();
    assert!(log.is_exact(), "{log:#?}");
    assert_eq!(log.timed_edits[1].requests_before, 1);
    let (engine, replayed) = offline(&loaded, Some(&log), &played);
    let amount = engine.get_control("it", "amount").unwrap();
    assert_eq!(amount, ControlValue::Number(0.75));
    assert_eq!(first_difference(&played, &replayed), None);
}

fn add_tone() -> StructuralEdit {
    add("tone", "oscillator", serde_json::json!({}))
}

#[test]
fn a_replayed_edit_plays_the_step_it_removes_and_sets_what_it_builds() {
    // At the scheduler's step, one batch removes it and adds an oscillator
    // set to 330 Hz on the right.
    let at = step_sample() as u64;
    let batch = [
        remove("sched"),
        add_tone(),
        set("tone", "frequency", 330.0),
        connect("tone", "audio", "dac", "audio_right"),
    ];
    let when = EditWhen::AtSample { sample: at };
    let (log, played) = session(&batch, &when, (0, at as usize / BLOCK + 200));
    assert!(log.is_exact(), "{log:#?}");
    assert_eq!(log.timed_edits[0].landed(), Some(at));
    let frequency = LoggedSetting {
        key: "frequency".into(),
        value: ControlValue::Number(330.0),
    };
    assert_eq!(log.timed_edits[0].built[0].writes, [frequency]);

    let engine = replayed(&log, &played);
    // The removed scheduler's step was heard: the mixer's level halved.
    assert_eq!(
        engine.get_control("mix", "level.0").unwrap(),
        ControlValue::Number(0.5)
    );
}

#[test]
fn a_replayed_edit_on_a_beat_latches_its_clock_before_its_tempo_write() {
    // On the next bar, a batch adds a module and slows the clock it counts
    // on: live, the clock latches on the beat the edit is taken, then the
    // tempo applies with the batch.
    let batch = [add_tone(), set("clock", "bpm", 90.0)];
    let bar = EditWhen::NextBeat {
        every: 4.0,
        offset: 0.0,
        clock: None,
    };
    let (log, played) = session(&batch, &bar, (500, 4_000));
    assert!(log.is_exact(), "{log:#?}");
    assert!(log.timed_edits[0].landed().is_some());
    replayed(&log, &played);
}
