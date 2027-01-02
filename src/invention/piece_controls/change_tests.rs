//! What reloads, edits, batches and replays make of a piece's own controls,
//! live and offline.

use serde_json::{json, Value};

use super::super::tests::{at, intensity, piece, setting, Both};
use crate::rpc::{EditWhen, RequestState, StructuralEdit};
use crate::{ControlWrite, Invention, RenderEngine};

fn parsed(document: &Value) -> Invention {
    Invention::from_json(&document.to_string()).unwrap()
}

impl Both {
    pub(in crate::invention::piece_controls) fn reload(&mut self, document: &Value) {
        self.live.0.reload(parsed(document)).unwrap();
        self.offline.reload(parsed(document)).unwrap();
        self.heard();
    }

    fn listed(&self) -> [Vec<String>; 2] {
        let live = self.live.0.list_all_controls();
        let offline = self.offline.list_controls(None).unwrap();
        [live, offline].map(|listed| {
            let own = listed.into_iter().filter(|(module, _)| module == "piece");
            own.flat_map(|(_, controls)| controls.into_iter().map(|meta| meta.key))
                .collect()
        })
    }

    #[track_caller]
    fn lists(&self, wanted: &[&str]) {
        assert_eq!(self.listed(), [wanted, wanted]);
    }
}

/// `intensity`, moving one setting by a straight line over `min` to `max`.
fn moving(module: &str, control: &str, min: f64, max: f64) -> Value {
    json!({ "control": "intensity", "moves": [setting(module, control, min, max)] })
}

/// A reload takes up what its document declares, moving nothing: a control
/// whose settings change stands where it stood and moves the new ones, one
/// it adds starts at its value, one it drops is gone.
#[test]
fn a_reload_changes_what_the_controls_move() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.turn("piece", "intensity", 1.0);
    both.stands(1.0, 1000.0, 0.25);

    both.reload(&piece(json!([moving("mix", "level.0", 0.0, 1.0)])));
    both.stands(1.0, 1000.0, 0.25);
    both.turn("piece", "intensity", 0.5);
    both.stands(0.5, 1000.0, 0.5);

    let mut warmth = moving("osc", "frequency", 200.0, 400.0);
    warmth["control"] = json!("warmth");
    warmth["value"] = json!(0.25);
    let both_listed = piece(json!([warmth, moving("mix", "level.0", 0.0, 1.0)]));
    both.reload(&both_listed);
    both.lists(&["warmth", "intensity"]);
    both.stands(0.5, 1000.0, 0.5);
    both.turn("piece", "warmth", 0.5);
    both.turn("piece", "intensity", 0.25);
    both.stands(0.25, 300.0, 0.25);

    both.reload(&piece(json!([])));
    both.lists(&[]);
    assert!(both.live.0.get_control("piece", "intensity").is_err());
    both.reload(&piece(json!([intensity(Some(0.0))])));
    both.stands(0.0, 300.0, 0.25);
}

/// A `value` the document changes brings the control there and no setting
/// with it; one it leaves alone leaves the control where it was turned.
#[test]
fn a_reload_changing_a_value_moves_no_setting() {
    let mut both = Both::playing(&piece(json!([intensity(Some(0.25))])));
    both.turn("piece", "intensity", 0.5);
    let mut relabeled = piece(json!([intensity(Some(0.25))]));
    relabeled["shown_controls"][0]["label"] = json!("Drive");
    both.reload(&relabeled);
    both.stands(0.5, 600.0, 0.5);
    both.reload(&piece(json!([intensity(Some(0.75))])));
    both.stands(0.75, 600.0, 0.5);
}

/// A control a reload adds with no `value` starts where its first setting
/// plays, not where the document has it, so its first touch moves nothing
/// far; unless the reload writes that setting, by its own key or by one
/// replacing it, or builds its module.
#[test]
fn a_control_a_reload_adds_starts_where_its_first_setting_plays() {
    let tuned = |module_type: &str, frequency: f64| {
        let mut document = piece(json!([intensity(None)]));
        document["modules"][1] = json!({ "id": "osc", "type": module_type,
            "config": { "frequency": frequency } });
        document
    };
    let cases = [
        (tuned("oscillator", 400.0), 1.0, 1000.0),
        (tuned("oscillator", 600.0), 0.5, 600.0),
        (tuned("macro_oscillator", 400.0), 0.25, 400.0),
    ];
    for (reloaded, stands, frequency) in cases {
        let mut bare = tuned("oscillator", 400.0);
        bare["shown_controls"] = json!([]);
        let mut both = Both::playing(&bare);
        both.turn("osc", "frequency", 1000.0);
        both.reload(&reloaded);
        both.stands(stands, frequency, 0.5);
    }

    let weighing = |weights: Value, shown: Value| {
        let mut document = piece(shown);
        document["modules"][0] = json!({ "id": "spare", "type": "melody",
            "config": { "note_weights": weights } });
        document
    };
    let own = json!([moving("spare", "note_weight.0", 0.0, 10.0)]);
    let mut both = Both::playing(&weighing(json!([1.0, 1.0]), json!([])));
    both.turn("spare", "note_weight.0", 10.0);
    both.reload(&weighing(json!([5.0, 1.0]), own));
    both.stands(0.5, 400.0, 0.5);
}

/// One added over an instrument's setting starts where that plays, though
/// another key moved it, and though the reload changes the voice count.
#[test]
fn a_control_added_over_an_instruments_setting_starts_where_that_plays() {
    let pad = |voices: usize, shown: Value| {
        let pad = include_str!("../../../tests/fixtures/voices/pad_voice.json");
        let mut pad: Value = serde_json::from_str(pad).unwrap();
        let second = json!({ "name": "glow", "module": "filter", "control": "cutoff" });
        pad["controls"].as_array_mut().unwrap().push(second);
        let mut document = piece(shown);
        document["developments"] = json!([{ "name": "pad_voice", "definition": pad }]);
        document["modules"][0] = json!({ "id": "spare", "type": "pad_voice",
            "config": { "voice_count": voices } });
        document
    };
    let own = json!([moving("spare", "warmth", 1000.0, 3000.0)]);
    for voices in [2, 4] {
        let mut both = Both::playing(&pad(2, json!([])));
        both.turn("spare", "glow", 2000.0);
        both.reload(&pad(voices, own.clone()));
        both.stands(0.5, 400.0, 0.5);
    }
}

/// `calm`, a second control, moving what nothing else does.
fn calm() -> Value {
    json!({ "control": "calm", "moves": [setting("spare", "rate", 1.0, 2.0)] })
}

/// A write waiting on a control applies to it though a change adds, drops,
/// reorders or strips another meanwhile, and is refused once its own goes.
#[test]
fn a_write_waiting_on_a_control_follows_it() {
    let alone = piece(json!([intensity(None)]));
    let first = piece(json!([calm(), intensity(None)]));
    let second = piece(json!([intensity(None), calm()]));
    let cases = [
        (&alone, Some(&first), 1.0),
        (&first, Some(&alone), 1.0),
        (&first, Some(&second), 1.0),
        (&first, None, 1.0),
    ];
    for (n, (before, after, stands)) in cases.into_iter().enumerate() {
        let mut both = Both::playing(before);
        both.heard();
        both.write(&[at(1300, "piece", "intensity", 1.0)]);
        match after {
            Some(after) => both.reload(after),
            None => {
                both.live.0.remove_module("spare").unwrap();
                both.offline.remove_module("spare").unwrap();
                both.heard();
            }
        }
        both.stands(0.25, 400.0, 0.5);
        let heard = both.heard();
        assert!(heard[0] == heard[1], "case {n} sounds otherwise");
        both.stands(stands, 1000.0, 0.25);
    }

    // Nothing of a dropped control's lands on the one now in its place.
    let mut both = Both::playing(&first);
    both.write(&[at(1300, "piece", "calm", 1.0)]);
    both.reload(&alone);
    both.heard();
    both.heard();
    both.stands(0.25, 400.0, 0.5);
}

/// A control a timed reload adds starts where its first setting plays as it
/// lands, though that moved while the reload waited, and a replay agrees.
#[test]
fn a_control_a_timed_reload_adds_starts_where_its_setting_plays_then() {
    let (bare, own) = (piece(json!([])), piece(json!([intensity(None)])));
    let mut both = Both::playing(&bare);
    let when = EditWhen::AtSample { sample: 700 };
    let change = both.offline.plan_reload(parsed(&own)).unwrap();
    let offline = both.offline.apply_reload_at(change, &when, None).unwrap();
    let live = both.live.0.reload_at(parsed(&own), &when, None).unwrap();
    both.write(&[ControlWrite::performed("osc", "frequency", 1000.0.into())]);
    let mut heard = both.heard()[0].clone();
    heard.extend(&both.heard()[0]);
    let live = both.live.0.request_status(&live.id).unwrap().state;
    let offline = both.offline.request_status(&offline.id).unwrap().state;
    assert_eq!([live, offline], [RequestState::Adopted; 2]);
    both.stands(1.0, 1000.0, 0.5);
    both.write(&[ControlWrite::performed("piece", "intensity", 0.5.into())]);
    heard.extend(&both.heard()[0]);
    replays(&both, &bare, &heard);
}

/// Each setting whose module goes takes its move, and the last takes the
/// control, from what plays as from the document.
#[test]
fn a_removed_module_takes_its_moves() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.live.0.remove_module("osc").unwrap();
    both.offline.remove_module("osc").unwrap();
    both.heard();
    both.turn("piece", "intensity", 0.5);
    let level = |both: &Both| both.offline.get_control("mix", "level.0").unwrap();
    assert_eq!(level(&both), 0.5.into());
    let edit = json!([{ "op": "remove_module", "id": "mix" }]);
    let edit: Vec<StructuralEdit> = serde_json::from_value(edit).unwrap();
    both.live.0.apply_edits(&edit).unwrap();
    both.offline.apply_edits(&edit).unwrap();
    both.heard();
    both.lists(&[]);
    for document in [both.live.0.document(), both.offline.document()] {
        assert!(document.unwrap().shown_controls.is_empty());
    }
}

/// A module put where the controls are reached, or in place of one they
/// move that cannot be moved so far, is refused with nothing changed; and
/// no edit removes them.
#[test]
fn an_edit_that_would_break_a_control_is_refused() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    let config = json!({});
    let live = both.live.0.add_module("piece", "lfo", &config).err();
    let offline = both.offline.add_module("piece", "lfo", &config).err();
    for refused in [live.unwrap().to_string(), offline.unwrap().to_string()] {
        assert!(refused.contains("rename the module 'piece'"), "{refused}");
    }
    let mut sweeping = piece(json!([intensity(None)]));
    let moves = sweeping["shown_controls"][0]["moves"].as_array_mut();
    moves.unwrap().push(setting("spare", "rate", 1.0, 50.0));
    both.reload(&sweeping);
    let live = &both.live.0;
    let live = live.swap_module("spare", "phaser", &config, true).err();
    let offline = both.offline.add_module("spare", "phaser", &config).err();
    let why = "moving 'spare.rate': target_range 1 to 50 lies outside the range";
    for refused in [live.unwrap().to_string(), offline.unwrap().to_string()] {
        assert!(refused.contains(why), "{refused}");
    }
    both.live.0.remove_module("piece").unwrap();
    both.turn("piece", "intensity", 1.0);
    both.stands(1.0, 1000.0, 0.25);
}

/// An edit batch and a schedule write no control of the piece's own, and
/// each says what does.
#[test]
fn a_batch_and_a_schedule_are_refused_saying_what_to_do_instead() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    let edit =
        json!([{ "op": "set_control", "module_id": "piece", "key": "intensity", "value": 1 }]);
    let edit: Vec<StructuralEdit> = serde_json::from_value(edit).unwrap();
    let live = both.live.0.apply_edits(&edit).unwrap_err().message;
    let offline = both.offline.apply_edits(&edit).unwrap_err().message;
    for refused in [live, offline] {
        assert!(
            refused.contains("write it live, alone or in a group"),
            "{refused}"
        );
    }
    let schedule =
        json!([{ "at_step": 0, "module": "piece", "control": "intensity", "value": 1.0 }]);
    let mut scheduled = piece(json!([intensity(None)]));
    let modules = scheduled["modules"].as_array_mut().unwrap();
    let config = json!({ "schedule": schedule });
    modules.push(json!({ "id": "plan", "type": "control_scheduler", "config": config }));
    let mut engine = RenderEngine::new(48_000);
    let refused = engine.load_invention(parsed(&scheduled)).unwrap_err();
    let refused = refused.to_string();
    assert!(
        refused.contains("schedule the settings it moves instead"),
        "{refused}"
    );
}

/// A timed reload changes them as it lands, holding what is written before,
/// and a replay of the log makes the same sound.
#[test]
fn a_timed_reload_lands_and_replays() {
    let document = piece(json!([intensity(Some(0.5))]));
    let mut both = Both::playing(&document);
    let when = EditWhen::AtSample { sample: 300 };
    let next = piece(json!([intensity(Some(0.5)), {
        "control": "calm", "value": 0.5, "moves": [setting("spare", "rate", 1.0, 2.0)]
    }]));
    both.write(&[ControlWrite::performed("piece", "intensity", 1.0.into())]);
    let change = both.offline.plan_reload(parsed(&next)).unwrap();
    let queued = both.offline.apply_reload_at(change, &when, None).unwrap();
    both.live.0.reload_at(parsed(&next), &when, None).unwrap();
    both.lists(&["intensity"]);
    let mut heard = both.heard();
    let landed = both.offline.request_status(&queued.id).unwrap();
    assert_eq!(landed.state, RequestState::Adopted, "{landed:?}");
    both.stands(1.0, 1000.0, 0.25);
    both.write(&[ControlWrite::performed("piece", "intensity", 0.25.into())]);
    let after = both.heard();
    both.lists(&["intensity", "calm"]);
    both.stands(0.25, 400.0, 0.625);
    for (heard, after) in heard.iter_mut().zip(after) {
        heard.extend(after);
    }
    assert!(heard[0] == heard[1], "live and offline sound otherwise");

    replays(&both, &document, &heard[0]);
}

/// A replay of what played live over `document` sounds as `heard` did.
#[track_caller]
fn replays(both: &Both, document: &Value, heard: &[f32]) {
    let log = both.live.0.request_log();
    let mut second = RenderEngine::new(48_000);
    second.load_invention(parsed(document)).unwrap();
    second.replay(&log).unwrap();
    let mut replayed = vec![0.0; heard.len() * 2];
    second.render_interleaved(&mut replayed).unwrap();
    assert_eq!(second.replay_refused(), 0);
    assert!(replayed.into_iter().step_by(2).eq(heard.iter().copied()));
}

/// A module named `piece` that a timed reload removes for a control of the
/// piece's own is replayed as removed, wherever it was listed, and one it
/// adds as the control goes as added.
#[test]
fn a_module_and_the_controls_giving_way_to_each_other_replay() {
    let when = EditWhen::AtSample { sample: 300 };
    let own = piece(json!([intensity(None)]));
    for place in [0, 4] {
        let mut taken = piece(json!([]));
        let modules = taken["modules"].as_array_mut().unwrap();
        modules.insert(place, json!({ "id": "piece", "type": "lfo" }));
        for (before, after, key) in [(&taken, &own, "intensity"), (&own, &taken, "rate")] {
            let mut both = Both::playing(before);
            both.live.0.reload_at(parsed(after), &when, None).unwrap();
            let mut heard = both.live.1.render(8);
            let turn = ControlWrite::performed("piece", key, 1.0.into());
            let acks = both.live.0.write_controls(&[turn]);
            assert!(acks.error.is_none(), "{:?}", acks.error);
            heard.extend(both.live.1.render(8));
            replays(&both, before, &heard);
        }
    }
}
