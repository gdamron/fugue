//! What a timed edit's submitter learns of it: queued, landed, adopted with
//! the modules it built, expired, or cancelled with the reason. And what
//! other writes do to one waiting: an authored write to a module it keeps
//! is folded into its document, one to a module it rebuilds or removes, or
//! to a control it writes as it lands, cancels it, a performed write never
//! does, and so does any commit.

use super::*;
use crate::control_request::{Outcome, RequestId};
use crate::invention::declared::WriteOptions;
use crate::invention::orchestration::RuntimeSnapshot;
use crate::invention::publish::timed::EditTime;
use crate::invention::publish::timed_status::Ledger;
use crate::invention::publish::{CancelCause, EditState, Touched};
use crate::{ControlValue, ControlWriteIntent};

/// Blocks before a timed edit at [`LANDING`] has landed.
pub(super) const BLOCKS: usize = 6;
/// Where the rig's timed edits land, from sample 0.
pub(super) const LANDING: u64 = 64 * 3 + 9;

/// The runtime's control front door over the rig.
pub(super) fn front_door(rig: &Rig) -> RuntimeSnapshot {
    RuntimeSnapshot {
        state: Arc::clone(&rig.live.state),
        control_surfaces: Arc::clone(&rig.live.control_surfaces),
        event_sink: Default::default(),
        live: Some(rig.live.clone()),
        offline: None,
    }
}

/// Queues an edit at [`LANDING`] that rebuilds `osc1` as a square wave, or
/// removes `osc2` when `remove`. As a reload or an edit batch does, its
/// document is the one prepared now, replacing whatever is retained when
/// it is adopted.
fn queue(rig: &Rig, remove: bool, ttl: Option<u64>) -> RequestId {
    let square = rig.build(
        "osc1",
        "oscillator",
        serde_json::json!({ "waveform": "square" }),
    );
    let mut change = rig.live.begin();
    if remove {
        change.remove("osc2");
    } else {
        change.upsert("osc1", square);
    }
    let prepared = change.prepare().unwrap();
    let document = rig.live.state.lock().unwrap().document.clone();
    let retain = move |state: &mut RuntimeState| state.document = document;
    let time = EditTime::AtSample(LANDING);
    rig.live.commit_when(prepared, time, ttl, retain).unwrap()
}

/// [`queue`] rebuilding `osc1`, writing osc2's frequency to `frequency` as
/// it lands.
pub(super) fn queue_writing(rig: &Rig, frequency: f32) -> RequestId {
    let square = rig.build(
        "osc1",
        "oscillator",
        serde_json::json!({ "waveform": "square" }),
    );
    let mut change = rig.live.begin();
    change.upsert("osc1", square);
    let prepared = change.prepare().unwrap();
    // The edit's document holds the value it writes, as an edit's batch
    // does.
    let document = rig.live.state.lock().unwrap().document.clone();
    let value = ControlValue::Number(frequency);
    let written = value.clone();
    let retain = move |state: &mut RuntimeState| {
        state.document = document;
        state.record_authored_control("osc2", "frequency", &written);
    };
    let time = EditTime::AtSample(LANDING);
    let write = ("osc2".to_string(), "frequency".to_string(), value);
    rig.live
        .commit_built_when(prepared, None, time, None, retain, &[write])
        .unwrap()
}

pub(super) fn state_of(rig: &Rig, id: RequestId) -> EditState {
    rig.live.timed_status(id).unwrap().state
}

/// `id.key` as the retained document and the module's stored config hold
/// it, once caught up with what the audio thread applied.
pub(super) fn recorded(rig: &Rig, id: &str, key: &str) -> (f64, f64) {
    rig.live.adopt_landed();
    let state = rig.live.state.lock().unwrap();
    let document = state.document.as_ref().unwrap();
    let spec = document.modules.iter().find(|spec| spec.id == id).unwrap();
    let number = |value: &serde_json::Value| value[key].as_f64().unwrap();
    (number(&spec.config), number(&state.modules[id].config))
}

pub(super) fn write(rig: &Rig, id: &str, key: &str, value: f32, intent: ControlWriteIntent) {
    let value = ControlValue::Number(value);
    front_door(rig)
        .set_control_with_intent(id, key, value, intent)
        .unwrap();
}

#[test]
fn an_edit_reports_queued_landed_and_adopted_with_what_it_built() {
    let mut rig = Rig::new(BASE);
    let id = queue(&rig, false, None);
    let queued = rig.live.timed_status(id).unwrap();
    assert_eq!(
        (queued.state, queued.sample),
        (EditState::Queued, Some(LANDING))
    );

    rig.render(BLOCKS);
    // The next call taking the publisher adopts it.
    let adopted = rig.live.timed_status(id).unwrap();
    assert_eq!(adopted.state, EditState::Adopted);
    assert_eq!((adopted.sample, adopted.due), (Some(LANDING), None));
    assert_eq!(adopted.built, ["osc1"]);
    assert!(adopted.removed.is_empty());
    let changes: Vec<_> = rig.live.take_timed_changes();
    assert_eq!(changes.len(), 1, "one entry per edit, at its latest");
    assert_eq!(changes[0].state, EditState::Adopted);
    assert!(rig.live.take_timed_changes().is_empty());

    let committed = rig.live.take_timed_committed(id).unwrap();
    assert_eq!(committed.stopped, ["osc1"]);
    assert_eq!(committed.started.len(), 1);
    assert!(rig.live.take_timed_committed(id).is_none(), "taken once");
}

#[test]
fn an_edit_whose_ttl_passes_first_reports_expired() {
    let mut rig = Rig::new(BASE);
    let id = queue(&rig, true, Some(64));
    rig.render(BLOCKS);
    assert_eq!(state_of(&rig, id), EditState::Expired);
    assert_eq!(rig.module_ids(), ["osc1", "osc2", "dac"]);
}

#[test]
fn any_commit_cancels_a_waiting_edit_and_says_so() {
    // A structural change, then an empty one that records a document (a
    // reload or edit batch writing controls only).
    let structural = |rig: &Rig| {
        rig.live
            .connect(edge("osc1", "audio", "osc2", "frequency_mod"))
            .unwrap();
    };
    let document = |rig: &Rig| {
        let empty = rig.live.begin().prepare().unwrap();
        rig.live.commit_with(empty, |_| {}).unwrap();
    };
    for commit in [structural, document] {
        let mut rig = Rig::new(BASE);
        let id = queue(&rig, false, None);
        commit(&rig);
        assert_eq!(
            state_of(&rig, id),
            EditState::Cancelled(CancelCause::Commit)
        );
        rig.render(BLOCKS);
        // Refused `TargetGone` once due, still reported as cancelled.
        assert_eq!(
            state_of(&rig, id),
            EditState::Cancelled(CancelCause::Commit)
        );
        let osc1 = &rig.live.state.lock().unwrap().modules["osc1"];
        assert_eq!(
            osc1.config.get("waveform"),
            Some(&serde_json::json!("sine"))
        );
    }
}

#[test]
fn an_edit_that_changes_nothing_cancels_nothing() {
    let mut rig = Rig::new(BASE);
    let id = queue(&rig, false, None);
    rig.live.remove_module("missing").unwrap();
    assert_eq!(state_of(&rig, id), EditState::Queued);
    rig.render(BLOCKS);
    assert_eq!(state_of(&rig, id), EditState::Adopted);
}

#[test]
fn an_authored_write_to_a_kept_module_is_folded_into_the_edit() {
    let mut rig = Rig::new(BASE);
    let id = queue(&rig, false, None);
    write(&rig, "osc2", "frequency", 660.0, ControlWriteIntent::Author);
    rig.render(1); // applied, before the landing
    assert_eq!(state_of(&rig, id), EditState::Queued);
    assert_eq!(recorded(&rig, "osc2", "frequency").0, 660.0);

    rig.render(BLOCKS);
    assert_eq!(state_of(&rig, id), EditState::Adopted);
    // The edit's own document replaced the retained one, then took the
    // write again: neither loses out.
    assert_eq!(recorded(&rig, "osc2", "frequency"), (660.0, 660.0));
    let osc1 = &rig.live.state.lock().unwrap().modules["osc1"];
    assert_eq!(
        osc1.config.get("waveform"),
        Some(&serde_json::json!("square"))
    );
}

#[test]
fn an_authored_write_to_a_module_the_edit_replaces_cancels_it() {
    for (remove, module) in [(false, "osc1"), (true, "osc2")] {
        let mut rig = Rig::new(BASE);
        let id = queue(&rig, remove, None);
        write(&rig, module, "frequency", 330.0, ControlWriteIntent::Author);
        let cause = CancelCause::AuthoredWrite {
            module_id: module.to_string(),
            key: "frequency".to_string(),
            touches: if remove {
                Touched::Removed
            } else {
                Touched::Rebuilt
            },
        };
        assert_eq!(state_of(&rig, id), EditState::Cancelled(cause));
        rig.render(BLOCKS);
        assert_eq!(rig.module_ids(), ["osc1", "osc2", "dac"]);
        assert_eq!(recorded(&rig, module, "frequency"), (330.0, 330.0));
    }
}

#[test]
fn a_performed_write_never_cancels_an_edit() {
    let mut rig = Rig::new(BASE);
    let id = queue(&rig, false, None);
    write(
        &rig,
        "osc1",
        "frequency",
        330.0,
        ControlWriteIntent::Perform,
    );
    write(
        &rig,
        "osc2",
        "frequency",
        330.0,
        ControlWriteIntent::Perform,
    );
    assert_eq!(state_of(&rig, id), EditState::Queued);
    rig.render(BLOCKS);
    assert_eq!(state_of(&rig, id), EditState::Adopted);
    assert_eq!(recorded(&rig, "osc2", "frequency").0, 550.0);
}

#[test]
fn a_refused_authored_write_leaves_the_edit_waiting() {
    let rig = Rig::new(BASE);
    let id = queue(&rig, false, None);
    let door = front_door(&rig);
    let unknown = door.set_control_with_intent(
        "osc1",
        "nope",
        ControlValue::Number(1.0),
        ControlWriteIntent::Author,
    );
    assert!(unknown.is_err());
    let not_a_number = door.set_control_with_intent(
        "osc1",
        "frequency",
        ControlValue::String("loud".to_string()),
        ControlWriteIntent::Author,
    );
    assert!(not_a_number.is_err());
    assert_eq!(state_of(&rig, id), EditState::Queued);
}

/// An authored write that applies before a timed edit rebuilding its
/// module lands is recorded, then replaced by the edit's document, as the
/// module it wrote is replaced in what plays.
#[test]
fn a_write_applied_before_a_landing_that_rebuilds_its_module_is_replaced() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc1", "frequency", 330.0, ControlWriteIntent::Author);
    let id = queue(&rig, false, None);
    rig.render(BLOCKS); // the write applies, then the edit lands
    assert_eq!(state_of(&rig, id), EditState::Adopted);
    let playing = rig.live.control_surfaces.lock().unwrap()["osc1"].clone();
    let frequency = playing.get_control("frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(440.0), "the square plays");
    assert_eq!(
        recorded_document(&rig, "osc1"),
        440.0,
        "the edit's document"
    );
}

/// An authored write that applies before a timed edit writing its control
/// lands is recorded, then replaced by the edit's write, as it is in what
/// plays: never made again.
#[test]
fn a_write_applied_before_a_landing_that_writes_its_control_is_replaced() {
    let mut rig = Rig::new(BASE);
    write(&rig, "osc2", "frequency", 660.0, ControlWriteIntent::Author);
    let id = queue_writing(&rig, 440.0);
    rig.render(BLOCKS); // the write applies, then the edit lands
    assert_eq!(state_of(&rig, id), EditState::Adopted);
    rig.render(1);
    let playing = rig.live.control_surfaces.lock().unwrap()["osc2"].clone();
    assert_eq!(playing.get_control("frequency").unwrap(), 440.0.into());
    assert_eq!(recorded_document(&rig, "osc2"), 440.0);
}

#[test]
fn an_authored_write_after_the_edit_lands_reaches_the_module_playing() {
    let mut rig = Rig::new(BASE);
    let id = queue(&rig, false, None);
    rig.render(BLOCKS);
    write(&rig, "osc1", "frequency", 330.0, ControlWriteIntent::Author);
    assert_eq!(state_of(&rig, id), EditState::Adopted);
    rig.render(1);
    let playing = rig.live.control_surfaces.lock().unwrap()["osc1"].clone();
    let frequency = playing.get_control("frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(330.0));
    // Recorded in the document; the square wave's stored config names no
    // frequency, so it stays unrecorded there.
    rig.live.adopt_landed();
    let state = rig.live.state.lock().unwrap();
    let document = state.document.as_ref().unwrap();
    let osc1 = document.modules.iter().find(|spec| spec.id == "osc1");
    assert_eq!(osc1.unwrap().config["frequency"], 330.0);
}

/// An edit adopted before its outcome arrives is announced adopted once:
/// the sample it landed on fills in quietly, for reads.
#[test]
fn a_landing_sample_after_adoption_is_not_announced_again() {
    use crate::control_request::Outcome;
    use crate::invention::publish::timed_status::Ledger;
    let mut ledger = Ledger::default();
    let id = RequestId(7);
    ledger.queued(id, None, None);
    ledger.adopted(id, Committed::default());
    let announced: Vec<_> = ledger.take_changes().into_iter().map(|s| s.state).collect();
    assert_eq!(announced, [EditState::Adopted]);

    ledger.outcome(id, Outcome::Applied { at: 4_096 });
    assert!(ledger.take_changes().is_empty(), "announced once");
    let read = ledger.status(id).unwrap();
    assert_eq!((read.state, read.sample), (EditState::Adopted, Some(4_096)));
}

/// A cancel reaching an edit already known expired, its publication not
/// yet freed, leaves it reported expired.
#[test]
fn an_expired_edit_is_never_reported_cancelled() {
    use crate::control_request::{Outcome, Refusal};
    use crate::invention::publish::timed_status::Ledger;
    let mut ledger = Ledger::default();
    let id = RequestId(7);
    ledger.queued(id, None, None);
    ledger.outcome(id, Outcome::Refused(Refusal::Expired));
    ledger.cancelled(id, CancelCause::Commit);
    assert_eq!(ledger.status(id).unwrap().state, EditState::Expired);
}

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
    assert_eq!(recorded_document(&rig, "osc2"), 330.0);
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
    assert_eq!(recorded_document(&rig, "osc2"), 660.0, "the commit's");
    assert_eq!(recorded_document(&rig, "osc1"), 220.0, "not replaced");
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
    assert_eq!(recorded_document(&rig, "osc2"), 550.0, "the commit's");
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
    assert_eq!(recorded_document(&rig, "osc2"), 330.0);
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
    assert_ne!(recorded_document(&rig, "osc2"), 660.0, "never recorded");
    assert_ne!(recorded_document(&rig, "osc2"), 330.0, "performed");
}

/// An authored write recorded is the last applied: after a performed
/// write, the author's recorded once it applies, not before.
#[test]
fn an_authored_write_is_recorded_once_it_applies() {
    let mut rig = Rig::new(BASE);
    let before = recorded_document(&rig, "osc2");
    write(&rig, "osc2", "frequency", 660.0, ControlWriteIntent::Author);
    let state = rig.live.state.lock().unwrap();
    let document = state.document.as_ref().unwrap();
    let spec = document.modules.iter().find(|spec| spec.id == "osc2");
    assert_eq!(spec.unwrap().config["frequency"], before, "not yet applied");
    drop(state);
    rig.render(1);
    assert_eq!(recorded_document(&rig, "osc2"), 660.0);
}

fn recorded_document(rig: &Rig, id: &str) -> f64 {
    rig.live.adopt_landed();
    let state = rig.live.state.lock().unwrap();
    let document = state.document.as_ref().unwrap();
    let spec = document.modules.iter().find(|spec| spec.id == id).unwrap();
    spec.config["frequency"].as_f64().unwrap()
}

/// Authored writers take turns from making a write to recording it, so
/// one recorded later was made later: a write made while another holds
/// its turn waits for it, rather than make its write and record it first.
#[test]
fn authored_writers_take_turns_from_write_to_record() {
    let mut rig = Rig::new(BASE);
    let turn = rig.live.authoring();
    let door = front_door(&rig);
    let (arrived, at_turn) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        on_turn(move || arrived.send(()).unwrap());
        let value = ControlValue::Number(660.0);
        door.set_control_with_intent("osc2", "frequency", value, ControlWriteIntent::Author)
    });
    at_turn.recv().expect("the writer takes a turn");
    assert!(rig.live.pending_requests().is_empty(), "and waits for it");
    drop(turn);
    writer.join().unwrap().unwrap();
    assert_eq!(rig.live.pending_requests().len(), 1);
    rig.render(1);
    assert_eq!(recorded(&rig, "osc2", "frequency"), (660.0, 660.0));
}

/// A lost outcome may still turn up: the edit is reported lost, then as
/// what became of it.
#[test]
fn a_lost_edit_is_corrected_once_its_outcome_turns_up() {
    let (first, waiting) = (RequestId(1), RequestId(2));
    let mut ledger = Ledger::default();
    ledger.queued(first, Some(64), None);
    ledger.queued(waiting, Some(128), None);
    ledger.take_changes();
    let states = |ledger: &mut Ledger| {
        let changes = ledger.take_changes().into_iter();
        changes
            .map(|edit| (edit.id, edit.state))
            .collect::<Vec<_>>()
    };

    ledger.lost(Some(waiting));
    assert_eq!(states(&mut ledger), [(first, EditState::Lost)]);
    ledger.outcome(first, Outcome::Applied { at: 64 });
    assert_eq!(states(&mut ledger), [(first, EditState::Landed)]);
}
