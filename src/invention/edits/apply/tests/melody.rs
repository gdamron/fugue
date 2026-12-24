//! Batches writing a melody, whose count and whole scale add and remove
//! the controls the writes after them name: each write is checked, made
//! and authored in the order given.

use serde_json::json;

use super::{add, config_of, doc, number, set, start, start_pumped, text, BASE};
use crate::invention::manual_backend::SAMPLE_RATE;
use crate::invention::runtime::RunningInvention;
use crate::rpc::RpcErrorCode;
use crate::{ControlValue, Invention};

/// A melody's degrees and weights as a module rebuilt from its retained
/// document config has them, against the live module.
pub(super) fn assert_document_rebuilds_the_live_melody(running: &RunningInvention) {
    let document = running.document().unwrap();
    let config = &document
        .modules
        .iter()
        .find(|spec| spec.id == "tune")
        .unwrap()
        .config;
    let rebuilt = crate::ModuleRegistry::default()
        .build("melody", SAMPLE_RATE, config)
        .unwrap()
        .control_surface
        .unwrap();
    let count = rebuilt.get_control("degree_count").unwrap();
    assert_eq!(
        Some(count.clone()),
        running.get_control("tune", "degree_count").ok()
    );
    let ControlValue::Number(count) = count else {
        unreachable!()
    };
    for i in 0..count as usize {
        for key in [format!("degree.{i}"), format!("note_weight.{i}")] {
            assert_eq!(
                rebuilt.get_control(&key).ok(),
                running.get_control("tune", &key).ok(),
                "{key} in {config}"
            );
        }
    }
}

#[test]
fn an_added_melody_binds_a_whole_scale_and_the_writes_after_it_in_order() {
    let (mut running, pump) = start(BASE);
    running
        .apply_edits(&[
            add("tune", "melody", json!({ "degrees": [0, 2, 4] })),
            set("tune", "degree.1", number(9.0)),
            set("tune", "degrees", ControlValue::String("[0, 5, 7]".into())),
            set("tune", "degree.1", number(4.0)),
            set("tune", "degree_count", number(5.0)),
        ])
        .expect("the batch commits");
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree.1").unwrap(),
        number(4.0)
    );
    assert_eq!(
        running.get_control("tune", "degree_count").unwrap(),
        number(5.0)
    );
    assert_eq!(
        running.get_control("tune", "degree.3").unwrap(),
        number(0.0)
    );
    assert_document_rebuilds_the_live_melody(&running);
}

/// BASE with a melody of `scale`.
fn with_melody(scale: serde_json::Value) -> Invention {
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "tune".into(),
        module_type: "melody".into(),
        name: None,
        config: json!({ "degrees": scale }),
    });
    document
}

#[test]
fn a_saved_melody_rebuilds_what_shrinking_and_growing_left_playing() {
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "tune".into(),
        module_type: "melody".into(),
        name: None,
        config: json!({ "degrees": [0, 2, 4, 5, 7, 9, 11], "note_weights": [4, 1, 2] }),
    });
    let (mut running, pump) = start_pumped(document);
    running
        .set_control("tune", "degree.6", number(1.0))
        .unwrap();
    running
        .set_control("tune", "degree_count", number(3.0))
        .unwrap();
    running
        .apply_edits(&[
            set("tune", "degree.1", number(3.0)),
            set("tune", "degree_count", number(10.0)),
        ])
        .expect("the batch commits");
    running
        .set_control("tune", "note_weight.8", number(5.0))
        .unwrap();
    running
        .set_control("tune", "degree_count", number(9.0))
        .unwrap();
    // The writes land as the audio thread applies them.
    pump.render(1);
    assert_document_rebuilds_the_live_melody(&running);
}

#[test]
fn a_saved_melody_forgets_what_a_whole_list_replaced() {
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "tune".into(),
        module_type: "melody".into(),
        name: None,
        config: json!({ "degrees": [0, 2, 4, 5, 7, 9, 11], "note_weights": [4, 1, 2] }),
    });
    let (mut running, pump) = start_pumped(document);
    running
        .set_control("tune", "degree_count", number(9.0))
        .unwrap();
    running
        .set_control("tune", "degree.1", number(11.0))
        .unwrap();
    running
        .set_control("tune", "note_weight.0", number(6.0))
        .unwrap();
    // A whole scale sets the count and every degree, keeping written weights.
    running
        .set_control("tune", "degrees", text("[0, 5]"))
        .unwrap();
    pump.render(1);
    assert_document_rebuilds_the_live_melody(&running);
    let config = config_of(&running, "tune");
    assert!(config.get("degree_count").is_none(), "{config}");
    assert!(config.get("degree.1").is_none(), "{config}");
    assert_eq!(config["note_weight.0"], json!(6));

    // Whole weights forget written weights, in a batch too; a degree
    // written after the scale is kept.
    running
        .apply_edits(&[
            set("tune", "note_weight.1", number(3.0)),
            set("tune", "degree.1", number(4.0)),
            set("tune", "note_weights", text("[2, 2]")),
        ])
        .expect("the batch commits");
    pump.render(1);
    assert_document_rebuilds_the_live_melody(&running);
    let config = config_of(&running, "tune");
    assert!(config.get("note_weight.0").is_none(), "{config}");
    assert!(config.get("note_weight.1").is_none(), "{config}");
    assert_eq!(config["degree.1"], json!(4));
}

#[test]
fn a_write_to_a_control_an_earlier_edit_removed_is_refused_at_its_index() {
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2, 3, 4, 5, 6])));
    let before = running.document().unwrap();
    let error = running
        .apply_edits(&[
            set("tune", "degree_count", number(3.0)),
            set("tune", "degree.6", number(12.0)),
        ])
        .expect_err("degree 6 is gone once the count is 3");
    assert_eq!(error.code, RpcErrorCode::InvalidEdit);
    assert_eq!(error.edit.as_ref().unwrap().index, 1);
    // Nothing changed: not the count, not the document.
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree_count").unwrap(),
        number(7.0)
    );
    assert_eq!(running.document().unwrap(), before);
}

#[test]
fn a_write_to_a_control_an_earlier_edit_added_commits() {
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2])));
    let report = running
        .apply_edits(&[
            set("tune", "degree_count", number(7.0)),
            set("tune", "degree.6", number(12.0)),
        ])
        .expect("degree 6 exists once the count is 7");
    assert!(report.controls_failed.is_empty(), "{report:?}");
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree.6").unwrap(),
        number(12.0)
    );
}

#[test]
fn writes_land_in_batch_order() {
    // Valid in order: the degree is written while it exists, then hidden or
    // removed by the count. Applying the final values in another order would
    // fail the degree's write.
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2, 3, 4, 5, 6])));
    let report = running
        .apply_edits(&[
            set("tune", "degree_count", number(9.0)),
            set("tune", "degree.8", number(12.0)),
            set("tune", "degree_count", number(3.0)),
        ])
        .expect("each write is valid where it stands");
    assert!(report.controls_failed.is_empty(), "{report:?}");
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree_count").unwrap(),
        number(3.0)
    );

    // A module the batch adds takes its writes in order too.
    running
        .apply_edits(&[
            add("second", "melody", json!({ "degrees": [0, 1, 2] })),
            set("second", "degree_count", number(7.0)),
            set("second", "degree.6", number(12.0)),
        ])
        .expect("the batch commits");
    pump.render(1);
    assert_eq!(
        running.get_control("second", "degree.6").unwrap(),
        number(12.0)
    );
}

#[test]
fn a_batch_sees_controls_an_earlier_authored_write_added() {
    // The melody's factory does not read a recorded `degree_count`; the
    // copy a batch checks against still has the degrees the authored write
    // added.
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2])));
    running
        .set_control("tune", "degree_count", number(7.0))
        .unwrap();
    running
        .apply_edits(&[set("tune", "degree.6", number(12.0))])
        .expect("degree 6 exists since the authored write");
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree.6").unwrap(),
        number(12.0)
    );
}

#[test]
fn a_control_is_settled_by_its_last_write() {
    // A live gesture shrank the melody below its authored count, so the
    // batch's first write to degree 6 fails when made; the count it then
    // restores lets the last write land. The control is written, not failed.
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2, 3, 4, 5, 6])));
    running
        .snapshot()
        .set_control_with_intent(
            "tune",
            "degree_count",
            number(3.0),
            crate::ControlWriteIntent::Perform,
        )
        .unwrap();
    let report = running
        .apply_edits(&[
            set("tune", "degree.6", number(12.0)),
            set("tune", "degree_count", number(7.0)),
            set("tune", "degree.6", number(13.0)),
        ])
        .expect("the batch commits");
    assert!(report.controls_failed.is_empty(), "{report:?}");
    assert!(report
        .controls_written
        .iter()
        .any(|written| written.key == "degree.6"));
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree.6").unwrap(),
        number(13.0)
    );
    let document = running.document().unwrap();
    let tune = document
        .modules
        .iter()
        .find(|spec| spec.id == "tune")
        .unwrap();
    assert_eq!(tune.config["degree.6"], json!(13));
}

#[test]
fn a_development_alias_hidden_by_a_later_count_is_not_refused() {
    // Writing a degree through a development's alias, then shrinking the
    // count through another, is valid in order.
    let document: Invention = serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{
            "name": "tuned",
            "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "m", "type": "melody", "config": { "degrees": [0, 1, 2, 3, 4, 5, 6] } }],
                "connections": [],
                "outputs": [{ "name": "freq", "from": "m", "from_port": "frequency" }],
                "controls": [
                    { "name": "deg6", "module": "m", "control": "degree.6" },
                    { "name": "count", "module": "m", "control": "degree_count" }
                ]
            }
        }],
        "modules": [{ "id": "t", "type": "tuned" }, { "id": "dac", "type": "dac" }],
        "connections": []
    }))
    .unwrap();
    let (mut running, pump) = start_pumped(document);
    running
        .apply_edits(&[
            set("t", "deg6", number(12.0)),
            set("t", "count", number(3.0)),
        ])
        .expect("each write is valid where it stands");
    pump.render(1);
    assert_eq!(running.get_control("t", "count").unwrap(), number(3.0));
}

#[test]
fn the_document_and_events_carry_what_a_write_left_after_later_writes() {
    // A shrinking count hides a degree written before it and the regrowing
    // count shows it as written, so the document and the event, which carry
    // the written value, match what the module plays.
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2, 3, 4, 5, 6])));
    let events = super::Events::listen(&running);
    running
        .apply_edits(&[
            set("tune", "degree.6", number(12.0)),
            set("tune", "degree_count", number(3.0)),
            set("tune", "degree_count", number(7.0)),
        ])
        .expect("the batch commits");
    pump.render(1);
    let live = running.get_control("tune", "degree.6").unwrap();
    let document = running.document().unwrap();
    let tune = document
        .modules
        .iter()
        .find(|spec| spec.id == "tune")
        .unwrap();
    let ControlValue::Number(live_number) = live.clone() else {
        unreachable!()
    };
    assert_eq!(
        tune.config["degree.6"].as_f64(),
        Some(f64::from(live_number))
    );
    let announced = events
        .control_changes()
        .into_iter()
        .find(|(module, key, _)| module == "tune" && key == "degree.6")
        .map(|(_, _, value)| value);
    assert_eq!(announced, Some(live));
}

#[test]
fn a_batch_writes_a_position_a_whole_scale_before_it_added() {
    let (mut running, pump) = start_pumped(with_melody(json!([0, 1, 2, 3, 4, 5, 6])));
    let scale = ControlValue::String("[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]".into());
    let report = running
        .apply_edits(&[
            set("tune", "degrees", scale),
            set("tune", "degree.8", number(3.0)),
        ])
        .expect("degree 8 exists once the scale is 10 long");
    assert!(report.controls_failed.is_empty(), "{report:?}");
    pump.render(1);
    assert_eq!(
        running.get_control("tune", "degree_count").unwrap(),
        number(10.0)
    );
    assert_eq!(
        running.get_control("tune", "degree.8").unwrap(),
        number(3.0)
    );
}
