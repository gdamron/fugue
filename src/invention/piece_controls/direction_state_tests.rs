//! What a piece's directions leave in its document, its listings and its
//! graph, live and offline alike.

use serde_json::{json, Value};

use super::going;
use crate::invention::piece_controls::tests::Both;
use crate::rpc::StructuralEdit;

fn retune(amount: f64) -> Value {
    json!([{ "module": "osc", "control": "frequency", "by": amount }])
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
