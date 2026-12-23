//! Answers too long for one page.

use super::*;

fn dense(id: &str) -> Value {
    let pattern: Vec<Value> = (0..16).map(|i| json!({ "note": i % 12 })).collect();
    piece(
        120.0,
        None,
        &[step_lane(id, pattern.into(), "beat_x4")],
        &[],
    )
}

fn every_page(document: &Value, mut request: Value) -> (usize, Vec<Value>) {
    let (mut pages, mut all) = (0, Vec::new());
    loop {
        let page = answer(document, request.clone());
        pages += 1;
        all.extend(notes(&page));
        match page["cursor"].as_str() {
            Some(cursor) => request["cursor"] = cursor.into(),
            None => return (pages, all),
        }
    }
}

fn key(note: &Value) -> String {
    format!(
        "{}|{}|{}|{}",
        note["start_seconds"], note["module_id"], note["voice"], note["pitch"]
    )
}

#[test]
fn pages_past_the_note_cap_chain_into_the_whole_range() {
    // 20 dense bars hold 320 notes, past the 256-note cap.
    let (pages, all) = every_page(&dense("dense"), json!({ "bars": 20 }));
    assert!(pages >= 2);
    assert_eq!(all.len(), 320);
    let unique: std::collections::HashSet<String> = all.iter().map(key).collect();
    assert_eq!(unique.len(), 320);
}

#[test]
fn pages_past_the_byte_cap_chain_into_the_whole_range() {
    // A 66-character id fills 48 KiB before 256 notes.
    let long = "a_rather_long_module_name_that_makes_every_note_bigger_than_usual_";
    let first = raw(&dense(long), json!({ "bars": 16 })).unwrap();
    let page: Value = serde_json::from_str(&first).unwrap();
    assert!(first.len() <= 48 * 1024);
    assert!(page["truncated"] == true && notes(&page).len() < 256);
    let (_, all) = every_page(&dense(long), json!({ "bars": 16 }));
    assert_eq!(all.len(), 256);
    let unique: std::collections::HashSet<String> = all.iter().map(key).collect();
    assert_eq!(unique.len(), 256);
}

#[test]
fn every_page_but_the_last_is_truncated_with_a_cursor() {
    let mut request = json!({ "bars": 64 });
    loop {
        let page = answer(&dense("dense"), request.clone());
        match page["cursor"].as_str() {
            Some(cursor) => {
                assert_eq!(page["truncated"], true);
                request["cursor"] = cursor.into();
            }
            None => {
                assert_eq!(page["truncated"], false);
                break;
            }
        }
    }
    let small = answer(&dense("dense"), json!({ "bars": 2 }));
    assert_eq!(
        (small["truncated"].clone(), small["cursor"].clone()),
        (json!(false), Value::Null)
    );
    assert_eq!(notes(&small).len(), 32);
}

#[test]
fn a_cursor_it_did_not_give_or_for_another_start_bar_is_refused() {
    let first = answer(&dense("dense"), json!({ "bars": 20 }));
    let cursor = first["cursor"].as_str().unwrap().to_owned();
    for request in [
        json!({ "bars": 20, "cursor": "not-a-cursor" }),
        json!({ "bars": 20, "start_bar": 1, "cursor": cursor }),
    ] {
        let error = raw(&dense("dense"), request).unwrap_err();
        assert!(error.contains("cursor"), "{error}");
    }
}

#[test]
fn the_halves_of_a_range_are_the_range() {
    let (_, whole) = every_page(&dense("dense"), json!({ "bars": 64 }));
    let (_, left) = every_page(&dense("dense"), json!({ "bars": 32 }));
    let (_, right) = every_page(&dense("dense"), json!({ "bars": 32, "start_bar": 32 }));
    let keys = |notes: &[Value]| notes.iter().map(key).collect::<Vec<_>>();
    assert_eq!([keys(&left), keys(&right)].concat(), keys(&whole));
}
