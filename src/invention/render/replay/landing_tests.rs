//! A replayed timed edit plays what live played around it: the step of a
//! scheduler it removes on that step, the values a batch set on a module
//! it built, and the clock latch of an edit taken on its beat.

use crate::invention::render::edit_tests::{document, step_sample};
use crate::rpc::{EditWhen, StructuralEdit};
use crate::{ControlValue, LoggedSetting, RenderEngine, RequestLog};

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

/// A timed reload that adds a module within a range replays within it.
#[test]
fn a_replayed_reload_narrows_what_it_did_live() {
    let mut piece: serde_json::Value = serde_json::from_str(&document(0)).unwrap();
    let tone = serde_json::json!({ "id": "tone", "type": "oscillator" });
    piece["modules"].as_array_mut().unwrap().push(tone);
    let wire = serde_json::json!({
        "from": "tone", "from_port": "audio", "to": "dac", "to_port": "audio_right"
    });
    piece["connections"].as_array_mut().unwrap().push(wire);
    piece["shown_controls"] = serde_json::json!([
        { "module": "tone", "control": "frequency", "range": { "min": 55.0, "max": 110.0 } }
    ]);
    let mut session = Session::start(&document(0));
    let at = EditWhen::AtSample { sample: 6_400 };
    let piece = serde_json::from_value(piece).unwrap();
    session.running.reload_at(piece, &at, None).unwrap();
    session.play(200);
    let (log, played) = session.finish();
    assert!(log.is_exact(), "{log:#?}");
    assert_eq!(log.timed_edits[0].built[0].ranges.len(), 1);
    let engine = replayed(&log, &played);
    let pitch = engine.get_control("tone", "frequency").unwrap();
    assert_eq!(pitch, ControlValue::Number(110.0));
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
