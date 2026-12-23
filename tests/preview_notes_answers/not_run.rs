//! Modules a preview names instead of running them.

use super::*;

fn code(id: &str) -> Value {
    json!({ "id": id, "type": "code", "config": { "script": "function tick() {}" } })
}

fn agent(id: &str) -> Value {
    json!({ "id": id, "type": "agent", "config": { "system_prompt": "Play something.", "prompt": "Now." } })
}

#[test]
fn code_and_agent_modules_are_named_not_run_and_the_rest_still_plays() {
    let plain = answer(&bass(&[]), json!({ "bars": 8 }));
    assert_eq!(plain["not_run"], json!([]));
    let hosted = answer(
        &bass(&[code("script"), agent("player")]),
        json!({ "bars": 8 }),
    );
    let mut not_run = hosted["not_run"].as_array().unwrap().clone();
    not_run.sort_by_key(|m| m["module_id"].as_str().unwrap().to_owned());
    assert_eq!(
        not_run,
        [
            json!({ "module_id": "player", "type": "agent" }),
            json!({ "module_id": "script", "type": "code" }),
        ]
    );
    assert!(!notes(&plain).is_empty());
    assert_eq!(hosted["notes"], plain["notes"]);
    assert_eq!(hosted["truncated"], false);
}

#[test]
fn an_agent_the_clock_triggers_is_named_not_run() {
    let mut triggered = bass(&[code("watcher"), agent("conductor")]);
    triggered["connections"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "from": "clock", "from_port": "beat_d4", "to": "conductor", "to_port": "trigger",
        }));
    fugue::RenderEngine::new(SAMPLE_RATE)
        .load_json(&triggered.to_string())
        .expect("the triggered document loads");
    let answer_triggered = answer(&triggered, json!({ "bars": 8 }));
    let mut ids: Vec<String> = answer_triggered["not_run"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["module_id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    assert_eq!(ids, ["conductor", "watcher"]);
    assert!(!notes(&answer_triggered).is_empty());
}

#[test]
fn hosted_modules_inside_a_development_are_named() {
    let mut nested = bass(&[json!({ "id": "holder", "type": "host_pair", "config": {} })]);
    nested["developments"] = json!([{ "name": "host_pair", "definition": {
        "version": "1.0.0", "title": "Host pair",
        "modules": [code("inner_script"), agent("inner_agent")], "connections": [],
    }}]);
    let inner = answer(&nested, json!({ "bars": 4 }));
    let type_of = |name: &str| {
        inner["not_run"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["module_id"].as_str().unwrap().contains(name))
            .map(|m| m["type"].clone())
    };
    assert_eq!(type_of("inner_script"), Some(json!("code")));
    assert_eq!(type_of("inner_agent"), Some(json!("agent")));
    assert!(!notes(&inner).is_empty());
}
