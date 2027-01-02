//! What a piece's directions leave in its document, its listings and its
//! graph, live and offline alike.

use serde_json::{json, Value};

use super::{go, going, BEAT};
use crate::invention::piece_controls::tests::{setting, Both};
use crate::rpc::{DiffBaseline, DiffQuery, DiffSource, RuntimeRevision, StructuralEdit};
use crate::ControlWrite;

fn retune(amount: f64) -> Value {
    json!([{ "module": "osc", "control": "frequency", "by": amount }])
}

/// Firing is a performance, however it is asked for: the document stays as
/// written, and a save would not keep what changed.
#[test]
fn firing_is_performed_and_never_written_down() {
    let changes = json!([
        { "module": "piece", "control": "intensity", "to": 1 },
        { "module": "tone", "control": "cutoff", "to": 600 },
    ]);
    let mut both = Both::playing(&going(changes, 0.0));
    let before = both.offline.document().unwrap();
    let intent = crate::ControlWriteIntent::Author;
    both.write(&[ControlWrite { intent, ..go() }]);
    both.heard();
    both.stands(1.0, 1000.0, 0.25);
    let live = both.live.0.document().unwrap();
    assert_eq!(live.to_json().unwrap(), before.to_json().unwrap());
    for snapshot in [both.live.0.snapshot(), both.offline.snapshot()] {
        let sounding = snapshot.performed_values();
        let revision = RuntimeRevision {
            session_id: "render".into(),
            revision: 1,
        };
        let source = DiffSource {
            baseline: (&before, DiffBaseline::Loaded),
            current: &before,
            sounding: &sounding,
            revision: &revision,
        };
        let page = source.page(&DiffQuery::default()).unwrap();
        let found: Vec<_> = (page.performed.iter())
            .map(|value| format!("{}.{}", value.module_id, value.key))
            .collect();
        let wanted = [
            "piece.intensity",
            "osc.frequency",
            "mix.level.0",
            "tone.cutoff",
        ];
        for wanted in wanted {
            assert!(found.contains(&wanted.to_string()), "{found:?}");
        }
        assert_eq!(found.len(), wanted.len(), "{found:?}");
    }
}

/// A direction is listed with the piece's own controls, called and described
/// as the piece says; one in words only is not. Saying it otherwise changes
/// the listing.
#[test]
fn a_direction_is_listed_in_the_words_of_the_piece() {
    let mut document = going(retune(100.0), 0.0);
    let mut both = Both::playing(&document);
    for (label, means) in [("Go", "Goes."), ("Off", "Goes off.")] {
        document["directions"][1]["label"] = json!(label);
        document["directions"][1]["means"] = json!(means);
        both.reload(&document);
        let live = both.live.0.list_controls("piece").unwrap();
        let offline = both.offline.list_controls(Some("piece")).unwrap();
        for listed in [live, offline[0].1.clone()] {
            let keys: Vec<_> = listed.iter().map(|meta| &*meta.key).collect();
            assert_eq!(keys, ["intensity", "go"]);
            assert_eq!(listed[1].label.as_deref(), Some(label));
            assert_eq!(listed[1].description, means);
        }
    }
}

/// A reload that changes what a direction does, or its clock, takes effect
/// at the next firing, and the glide running goes on; one that drops every
/// direction and control leaves nothing to write.
#[test]
fn a_reload_changes_what_a_direction_does_next() {
    let mut document = going(retune(100.0), 2.0);
    let mut both = Both::playing(&document);
    both.write(&[go()]);
    both.play(BEAT);
    document["directions"][1]["changes"] = retune(-50.0);
    document["modules"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": "slow", "type": "clock", "config": { "bpm": 30.0 } }));
    document["main_clock"] = json!("slow");
    both.reload(&document);
    both.play(2 * BEAT);
    assert_eq!(both.reads("osc", "frequency"), 500.0);
    both.write(&[go()]);
    both.play(4 * BEAT);
    assert!(both.reads("osc", "frequency") > 450.0);
    both.play(17 * BEAT);
    assert_eq!(both.reads("osc", "frequency"), 450.0);
    // An own control before it goes, and another direction comes: a glide
    // of what is still there goes on, and the keys are found again.
    both.write(&[go()]);
    document["shown_controls"] = json!([]);
    let more = json!({ "control": "up", "label": "Up", "means": "Up.", "changes": retune(200.0) });
    document["directions"][0] = more;
    both.reload(&document);
    both.play(21 * BEAT);
    assert_eq!(both.reads("osc", "frequency"), 400.0);
    both.write(&[ControlWrite::performed("piece", "up", true.into())]);
    both.heard();
    assert_eq!(both.reads("osc", "frequency"), 600.0);
    document["directions"] = json!([]);
    both.reload(&document);
    assert!(both.live.0.get_control("piece", "go").is_err());
    assert!(both.offline.get_control("piece", "go").is_err());
}

/// A glide of a control of the piece's own follows it where a reload moves
/// it in the list.
#[test]
fn a_control_gliding_is_followed_through_a_reload() {
    let changes = json!([{ "module": "piece", "control": "intensity", "to": 1 }]);
    let mut document = going(changes, 2.0);
    let mut both = Both::playing(&document);
    both.write(&[go()]);
    both.play(BEAT);
    let depth = setting("tone", "resonance", 0.1, 0.5);
    let depth = json!({ "control": "depth", "value": 0.5, "moves": [depth] });
    let shown = document["shown_controls"].as_array_mut().unwrap();
    shown.insert(0, depth);
    both.reload(&document);
    both.play(2 * BEAT);
    both.stands(1.0, 1000.0, 0.25);
    assert_eq!(both.reads("piece", "depth"), 0.5);
}

/// A range the piece holds a control to only since it set off is the range it
/// is heading within, as it is the range it lands in.
#[test]
fn a_glide_heads_within_the_range_the_piece_holds_now() {
    let changes = json!([{ "module": "tone", "control": "cutoff", "to": 600 }]);
    let mut document = going(changes, 2.0);
    let mut both = Both::playing(&document);
    both.write(&[go()]);
    both.play(BEAT);
    let heading = |both: &Both| both.offline.control_heading("tone", "cutoff").unwrap();
    assert_eq!(heading(&both), 600.0.into());
    let held = json!({ "min": 1000, "max": 5000 });
    let shown = document["shown_controls"].as_array_mut().unwrap();
    shown.push(json!({ "module": "tone", "control": "cutoff", "range": held }));
    document.as_object_mut().unwrap().remove("directions");
    both.reload(&document);
    assert_eq!(heading(&both), 1000.0.into());
    both.play(2 * BEAT);
    assert_eq!(both.reads("tone", "cutoff"), 1000.0);
}

/// An edit that leaves a direction unable to make a change it keeps is
/// refused, as is a batch firing one.
#[test]
fn an_edit_a_direction_cannot_follow_is_refused() {
    let changes = json!([{ "module": "spare", "control": "bpm", "to": 900 }]);
    let mut both = Both::playing(&going(changes, 0.0));
    let fire = json!([{ "op": "set_control", "module_id": "piece", "key": "go", "value": true }]);
    let fire: Vec<StructuralEdit> = serde_json::from_value(fire).unwrap();
    let refused = both.live.0.apply_edits(&fire).unwrap_err().message;
    assert!(refused.contains("write it live"), "{refused}");
    let swap =
        json!([{ "op": "swap_module", "id": "spare", "module_type": "clock", "config": {} }]);
    let swap: Vec<StructuralEdit> = serde_json::from_value(swap).unwrap();
    let refused = both.live.0.apply_edits(&swap).unwrap_err().message;
    assert!(refused.contains("direction 'go'"), "{refused}");
}
