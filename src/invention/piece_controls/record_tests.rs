//! What writes to a piece's own controls leave in its document, live and
//! offline alike.

use serde_json::{json, Value};

use super::super::tests::{at, intensity, piece, setting, Both};
use crate::rpc::{
    DiffBaseline, DiffQuery, DiffSource, EditWhen, RequestState, RuntimeRevision, StructuralEdit,
};
use crate::{ControlWrite, Invention};

fn authored(module: &str, key: &str, value: f32) -> ControlWrite {
    ControlWrite {
        intent: crate::ControlWriteIntent::Author,
        ..ControlWrite::performed(module, key, value.into())
    }
}

impl Both {
    fn author(&mut self, module: &str, key: &str, value: f32) {
        self.write(&[authored(module, key, value)]);
        self.heard();
    }

    fn documents(&self) -> [Invention; 2] {
        [self.live.0.document(), self.offline.document()].map(Option::unwrap)
    }

    /// Each document loads with these, reading `value` as `wrote`.
    #[track_caller]
    fn saves(&self, wrote: Value, (intensity, frequency, level): (f32, f32, f32)) {
        for document in self.documents() {
            let saved = document.to_json().unwrap();
            let read: Value = serde_json::from_str(&saved).unwrap();
            assert_eq!(read["shown_controls"][0]["value"], wrote, "{saved}");
            let loaded = Both::playing(&read);
            loaded.stands(intensity, frequency, level);
        }
    }
}

/// An authored move is saved as the control's value and each setting's; a
/// hand on a setting after it as that setting's alone. What was performed
/// is saved nowhere.
#[test]
fn an_authored_move_saves_the_control_and_every_setting() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.author("piece", "intensity", 0.75);
    both.saves(json!(0.75), (0.75, 800.0, 0.375));
    both.author("osc", "frequency", 300.0);
    both.turn("piece", "intensity", 0.25);
    both.saves(json!(0.75), (0.75, 300.0, 0.375));
    both.author("piece", "intensity", 7.0);
    both.saves(json!(1.0), (1.0, 1000.0, 0.25));
}

/// Loading the first document again puts the control and its settings back
/// where it says.
#[test]
fn reloading_the_first_document_takes_an_authored_move_back() {
    let first = piece(json!([intensity(Some(0.5))]));
    let mut both = Both::playing(&first);
    both.author("piece", "intensity", 1.0);
    let read = || Invention::from_json(&first.to_string()).unwrap();
    both.live.0.reload(read()).unwrap();
    both.offline.reload(read()).unwrap();
    both.heard();
    both.stands(0.5, 400.0, 0.5);
    both.saves(json!(0.5), (0.5, 400.0, 0.5));
}

/// A performed move is a value a save would not keep, for the control and
/// for each setting it moved: the mixer's too, whose list of levels is not
/// read by key.
#[test]
fn a_performed_move_differs_from_the_document() {
    let mut both = Both::playing(&piece(json!([intensity(Some(0.25))])));
    both.turn("piece", "intensity", 0.5);
    let current = both.offline.document().unwrap();
    let performed = |sounding: &[_]| {
        let session_id = "render".into();
        let source = DiffSource {
            baseline: (&current, DiffBaseline::Loaded),
            current: &current,
            sounding,
            revision: &RuntimeRevision {
                session_id,
                revision: 1,
            },
        };
        let page = source.page(&DiffQuery::default()).unwrap();
        serde_json::to_value(page.performed).unwrap()
    };
    let snapshots = [both.live.0.snapshot(), both.offline.snapshot()];
    let [live, offline] = snapshots.map(|snapshot| performed(&snapshot.performed_values()));
    assert_eq!(live, offline);
    assert_eq!(
        offline,
        json!([
            { "module_id": "piece", "key": "intensity", "document": 0.25, "sounding": 0.5 },
            { "module_id": "osc", "key": "frequency", "document": 400.0, "sounding": 600 },
            { "module_id": "mix", "key": "level.0", "sounding": 0.5 },
        ])
    );
}

/// An authored move made while a timed edit waits is kept by it, unless the
/// edit would undo it: then the move stands and the edit is cancelled.
#[test]
fn an_authored_move_is_kept_by_a_timed_edit_or_cancels_it() {
    let when = EditWhen::AtSample { sample: 1500 };
    let adds = json!([{ "op": "add_module", "id": "more", "module_type": "lfo", "config": {} }]);
    let retunes =
        json!([{ "op": "set_control", "module_id": "osc", "key": "frequency", "value": 250 }]);
    for (edits, lands) in [(adds, true), (retunes, false)] {
        let mut both = Both::playing(&piece(json!([intensity(None)])));
        both.heard();
        let mut edits: Vec<StructuralEdit> = serde_json::from_value(edits).unwrap();
        if !lands {
            let add = json!({ "op": "add_module", "id": "more", "module_type": "lfo" });
            edits.push(serde_json::from_value(add).unwrap());
        }
        let live = both.live.0.apply_edits_at(&edits, &when, None).unwrap();
        let offline = both.offline.apply_edits_at(&edits, &when, None).unwrap();
        both.author("piece", "intensity", 1.0);
        both.heard();
        both.heard();
        let live = both.live.0.request_status(&live.id).unwrap().state;
        let offline = both.offline.request_status(&offline.id).unwrap().state;
        let wanted = match lands {
            true => RequestState::Adopted,
            false => RequestState::Cancelled,
        };
        assert_eq!([live, offline], [wanted; 2]);
        both.stands(1.0, 1000.0, 0.25);
        both.saves(json!(1.0), (1.0, 1000.0, 0.25));
    }
}

/// Each document loads sounding as its piece plays.
#[track_caller]
fn saves_what_plays(both: &Both, wanted: (f32, f32, f32)) {
    both.stands(wanted.0, wanted.1, wanted.2);
    for document in both.documents() {
        let read = serde_json::from_str(&document.to_json().unwrap()).unwrap();
        Both::playing(&read).stands(wanted.0, wanted.1, wanted.2);
    }
}

/// A module built again after a move, but before the move is recorded, is
/// saved as it was built, and the other settings as they were moved.
#[test]
fn a_module_rebuilt_right_after_a_move_is_saved_as_rebuilt() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.write(&[authored("piece", "intensity", 1.0)]);
    let config = json!({ "levels": [1.0] });
    both.live.0.add_module("mix", "mixer", &config).unwrap();
    both.offline.add_module("mix", "mixer", &config).unwrap();
    both.heard();
    saves_what_plays(&both, (1.0, 1000.0, 1.0));
}

/// A move made while a timed reload that changes what the control moves
/// waits is saved as it played: by what it moved then.
#[test]
fn a_move_before_a_reload_changing_it_is_saved_as_it_played() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.heard();
    let level = json!({ "module": "mix", "control": "level.0",
                        "target_range": { "min": 0.0, "max": 1.0 } });
    let next = piece(json!([{ "control": "intensity", "moves": [level] }]));
    let read = || Invention::from_json(&next.to_string()).unwrap();
    let when = EditWhen::AtSample { sample: 1500 };
    let live = both.live.0.reload_at(read(), &when, None).unwrap();
    let change = both.offline.plan_reload(read()).unwrap();
    let offline = both.offline.apply_reload_at(change, &when, None).unwrap();
    both.author("piece", "intensity", 1.0);
    both.heard();
    both.heard();
    let live = both.live.0.request_status(&live.id).unwrap().state;
    let offline = both.offline.request_status(&offline.id).unwrap().state;
    assert_eq!([live, offline], [RequestState::Adopted; 2]);
    saves_what_plays(&both, (1.0, 1000.0, 0.25));
}

/// A reload that starts the control anew right after a move, before the
/// move is recorded, saves the control where it starts, and the settings
/// where the move left them.
#[test]
fn a_reload_restarting_the_control_right_after_a_move_saves_what_plays() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    let running = &mut both.live.0;
    let acks = running.write_controls(&[authored("piece", "intensity", 1.0)]);
    assert!(acks.error.is_none(), "{:?}", acks.error);
    let next = piece(json!([intensity(Some(0.25))]));
    let next = Invention::from_json(&next.to_string()).unwrap();
    running.reload(next).unwrap();
    both.live.1.render(8);
    let read = |module: &str, key: &str| both.live.0.get_control(module, key).unwrap();
    assert_eq!(read("piece", "intensity"), 0.25.into());
    let saved = both.live.0.document().unwrap().to_json().unwrap();
    let loaded = Both::playing(&serde_json::from_str(&saved).unwrap());
    let number = |module: &str, key: &str| read(module, key).as_number().unwrap();
    loaded.stands(0.25, number("osc", "frequency"), number("mix", "level.0"));
}

/// Each engine's document loads with these settings where they stand on it.
#[track_caller]
fn saves_what_each_plays(both: &Both, settings: &[(&str, &str)]) {
    for (n, document) in both.documents().into_iter().enumerate() {
        let read = serde_json::from_str(&document.to_json().unwrap()).unwrap();
        let loaded = Both::playing(&read).offline;
        for (module, key) in settings {
            let stands = match n {
                0 => both.live.0.get_control(module, key).unwrap(),
                _ => both.offline.get_control(module, key).unwrap(),
            };
            let saved = loaded.get_control(module, key).unwrap();
            assert_eq!(saved, stands, "engine {n}, {module}.{key}");
        }
    }
}

/// Each of two commits made right after a move leaves of it what it does
/// not replace, though the first drops the control.
#[test]
fn a_module_rebuilt_after_the_control_goes_is_saved_as_rebuilt() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.write(&[authored("piece", "intensity", 1.0)]);
    let bare = || Invention::from_json(&piece(json!([])).to_string()).unwrap();
    both.live.0.reload(bare()).unwrap();
    both.offline.reload(bare()).unwrap();
    let config = json!({ "levels": [1.0] });
    both.live.0.add_module("mix", "mixer", &config).unwrap();
    both.offline.add_module("mix", "mixer", &config).unwrap();
    both.heard();
    let level = both.live.0.get_control("mix", "level.0").unwrap();
    assert_eq!(level, 1.0.into());
    saves_what_each_plays(&both, &[("osc", "frequency"), ("mix", "level.0")]);
}

/// A batch writing a whole value (a melody's weights) right after a move of
/// one of its parts is saved, as it plays, over the move.
#[test]
fn a_whole_value_written_right_after_a_move_is_saved_over_it() {
    let weight = setting("spare", "note_weight.0", 0.0, 10.0);
    let mut document = piece(json!([{ "control": "intensity", "moves": [weight] }]));
    let config = json!({ "note_weights": [1.0, 1.0] });
    document["modules"][0] = json!({ "id": "spare", "type": "melody", "config": config });
    let mut both = Both::playing(&document);
    both.write(&[authored("piece", "intensity", 1.0)]);
    let edit = json!([{ "op": "set_control", "module_id": "spare", "key": "note_weights",
                        "value": "[5.0, 1.0]" }]);
    let edit: Vec<StructuralEdit> = serde_json::from_value(edit).unwrap();
    both.live.0.apply_edits(&edit).unwrap();
    both.offline.apply_edits(&edit).unwrap();
    both.heard();
    let weight = both.live.0.get_control("spare", "note_weight.0").unwrap();
    assert_eq!(weight, 5.0.into());
    saves_what_each_plays(&both, &[("spare", "note_weight.0")]);
}

/// A timed move that applies just before a reload retuning one of its
/// settings is saved as it plays: the reload's value, and the rest moved.
#[test]
fn a_reload_retuning_a_setting_right_after_a_timed_move_saves_what_plays() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    let sample = both.heard()[0].len() as u64;
    let mut timed = at(sample, "piece", "intensity", 1.0);
    timed.intent = crate::ControlWriteIntent::Author;
    both.write(&[timed]);
    let mut next = piece(json!([intensity(None)]));
    next["modules"][1]["config"]["frequency"] = json!(250.0);
    let next = || Invention::from_json(&next.to_string()).unwrap();
    both.live.0.reload(next()).unwrap();
    both.offline.reload(next()).unwrap();
    both.heard();
    let frequency = both.live.0.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, 250.0.into());
    saves_what_each_plays(&both, &[("osc", "frequency"), ("mix", "level.0")]);
}
