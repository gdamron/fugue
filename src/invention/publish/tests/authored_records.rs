//! When the retained document records an authored write: once it applies,
//! unless a commit or a landing timed edit replaced it first.

use super::timed_status::{front_door, queue, recorded, state_of, write, BLOCKS};
use super::*;
use crate::invention::declared::WriteOptions;
use crate::{ControlValue, ControlWriteIntent};

/// An untimed change published between an authored write and its
/// applying leaves the write to be recorded as it applies.
#[test]
fn an_untimed_change_before_a_write_applies_leaves_it_recorded() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc2", "frequency", 330.0, ControlWriteIntent::Author);
    let saw = rig.build(
        "osc1",
        "oscillator",
        serde_json::json!({ "waveform": "saw" }),
    );
    let mut change = rig.live.begin();
    change.upsert("osc1", saw);
    rig.live.commit(change.prepare().unwrap()).unwrap();
    rig.render(1);
    assert_eq!(recorded_document(&rig.live, "osc2", "frequency"), 330.0);
}

/// An untimed change rebuilding a module, published while an authored
/// write to it waits to apply, replaces it: the write applies, if at all,
/// to the module replaced, so it is never recorded.
#[test]
fn an_untimed_rebuild_before_a_write_applies_forgets_it() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc1", "frequency", 330.0, ControlWriteIntent::Author);
    let saw = rig.build(
        "osc1",
        "oscillator",
        serde_json::json!({ "waveform": "saw" }),
    );
    let mut change = rig.live.begin();
    change.upsert("osc1", saw);
    rig.live.commit(change.prepare().unwrap()).unwrap();
    rig.render(1);
    rig.live.adopt_landed();
    let state = rig.live.state.lock().unwrap();
    let document = state.document.as_ref().unwrap();
    let osc1 = document.modules.iter().find(|spec| spec.id == "osc1");
    let config = &osc1.unwrap().config;
    assert_eq!(config.get("frequency"), None, "the saw's own: {config}");
}

/// A commit recording a document that writes a control (a reload's, an
/// edit batch's), made while an authored write to it waits to apply,
/// replaces it, as its own write to the control follows it.
#[test]
fn a_commit_writing_a_control_before_a_write_to_it_applies_forgets_it() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc2", "frequency", 330.0, ControlWriteIntent::Author);
    write(&rig, "osc1", "frequency", 220.0, ControlWriteIntent::Author);
    let prepared = rig.live.begin().prepare().unwrap();
    let retain = |state: &mut RuntimeState| {
        state.record_authored_control("osc2", "frequency", &ControlValue::Number(660.0));
    };
    rig.live.commit_with(prepared, retain).unwrap();
    rig.render(1);
    assert_eq!(
        recorded_document(&rig.live, "osc2", "frequency"),
        660.0,
        "the commit's"
    );
    assert_eq!(
        recorded_document(&rig.live, "osc1", "frequency"),
        220.0,
        "not replaced"
    );
}

/// A commit whose caller writes a control once it commits (an edit
/// batch's revert), to the value the document already holds, replaces an
/// authored write to it yet to be recorded: the document keeps the value
/// the commit's write plays.
#[test]
fn a_commit_writing_a_control_back_forgets_a_write_to_it_not_yet_recorded() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc2", "frequency", 330.0, ControlWriteIntent::Author);
    let mut prepared = rig.live.begin().prepare().unwrap();
    prepared.writes = vec![("osc2".into(), "frequency".into())];
    rig.live.commit_with(prepared, |_| {}).unwrap();
    rig.render(1);
    assert_eq!(
        recorded_document(&rig.live, "osc2", "frequency"),
        550.0,
        "the commit's"
    );
}

/// A timed edit keeping the module, landing after an authored write to it
/// applied, takes the write into its own document: the write plays on and
/// stays recorded.
#[test]
fn a_timed_edit_keeping_the_module_keeps_a_write_applied_before_it_lands() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc2", "frequency", 330.0, ControlWriteIntent::Author);
    let id = queue(&rig, false, None);
    rig.render(BLOCKS);
    assert_eq!(state_of(&rig, id), EditState::Adopted);
    rig.render(1);
    let playing = rig.live.control_surfaces.lock().unwrap()["osc2"].clone();
    let frequency = playing.get_control("frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(330.0));
    assert_eq!(recorded_document(&rig.live, "osc2", "frequency"), 330.0);
}

/// An authored write that loses at its sample, to a write of higher
/// priority, is never recorded: the document says what plays.
#[test]
fn an_authored_write_that_loses_is_never_recorded() {
    let mut rig = Rig::new(BASE);
    let door = front_door(&rig);
    let first = WriteOptions {
        priority: 1,
        ..WriteOptions::default()
    };
    let perform = ControlWriteIntent::Perform;
    door.submit_control("osc2", "frequency", 330.0.into(), perform, first)
        .unwrap();
    let author = ControlWriteIntent::Author;
    let options = WriteOptions::default();
    let ack = door.submit_control("osc2", "frequency", 660.0.into(), author, options);
    assert!(ack.unwrap().request.is_some(), "submitted as a request");
    rig.render(1);
    let playing = rig.live.control_surfaces.lock().unwrap()["osc2"].clone();
    assert_eq!(playing.get_control("frequency").unwrap(), 330.0.into());
    assert_ne!(
        recorded_document(&rig.live, "osc2", "frequency"),
        660.0,
        "never recorded"
    );
    assert_ne!(
        recorded_document(&rig.live, "osc2", "frequency"),
        330.0,
        "performed"
    );
}

/// An authored write recorded is the last applied: after a performed
/// write, the author's recorded once it applies, not before.
#[test]
fn an_authored_write_is_recorded_once_it_applies() {
    let mut rig = Rig::new(BASE);
    let before = recorded_document(&rig.live, "osc2", "frequency");
    write(&rig, "osc2", "frequency", 660.0, ControlWriteIntent::Author);
    assert_eq!(
        recorded_document(&rig.live, "osc2", "frequency"),
        before,
        "not yet applied"
    );
    rig.render(1);
    assert_eq!(recorded_document(&rig.live, "osc2", "frequency"), 660.0);
}

/// Authored writers take turns from making a write to recording it, so
/// one recorded later was made later: a writer finds the turn held while
/// another has it, and waits for it before it makes its write.
#[test]
fn authored_writers_take_turns_from_write_to_record() {
    let mut rig = Rig::new(BASE);
    let turn = rig.live.authoring();
    let (door, live) = (front_door(&rig), rig.live.clone());
    let (arrived, at_turn) = std::sync::mpsc::channel();
    let (released, release) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let waited_on = live.clone();
        on_turn(move || arrived.send(turn_is_held(&waited_on)).unwrap());
        // Once the other has let go, the turn is held only if it is this writer's.
        on_turn_taken(move || {
            release.recv().expect("the other's turn ends");
            assert!(turn_is_held(&live), "went on without its turn");
        });
        let value = ControlValue::Number(660.0);
        door.set_control_with_intent("osc2", "frequency", value, ControlWriteIntent::Author)
    });
    let held = at_turn.recv().expect("the writer takes a turn");
    assert!(held, "the turn is another's");
    assert!(rig.live.pending_requests().is_empty(), "and made no write");
    drop(turn);
    released.send(()).unwrap();
    writer.join().unwrap().unwrap();
    assert_eq!(rig.live.pending_requests().len(), 1);
    rig.render(1);
    assert_eq!(recorded(&rig, "osc2", "frequency"), (660.0, 660.0));
}
