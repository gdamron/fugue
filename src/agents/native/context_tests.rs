use serde_json::{json, Value};

use super::{build_request_packet, history_limits, trim_history, HistoryLimits};
use crate::modules::AgentControls;
use crate::{Invention, InventionBuilder, NullBackend};

/// The packet an agent with `config` sends about a piece of a mixer, `mix`.
fn packet(config: Value) -> Result<Value, String> {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "mix", "type": "mixer", "config": { "levels": [0.25, 0.5, 0.125, 1.0], "master": 0.75 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [{ "from": "mix", "from_port": "audio_left", "to": "dac", "to_port": "audio" }]
    });
    let piece = Invention::from_json(&document.to_string()).unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(piece).unwrap();
    let running = (runtime.start_with_backend(NullBackend::new(48_000))).unwrap();
    let agent = AgentControls::new(true, "p".into(), "s".into(), "test:echo".into(), 0.0);
    let history = [json!("earlier")];
    build_request_packet("agent", &agent, &config, &running.controller(), &history)
}

fn context(binding: Value) -> Result<Value, String> {
    packet(json!({ "context": [binding] })).map(|packet| packet["context"].clone())
}

#[test]
fn a_binding_reads_a_config_a_control_or_the_controls_it_matches() {
    let whole = json!({ "name": "c", "from": "mix", "source": "config" });
    assert_eq!(context(whole).unwrap()["c"]["master"], 0.75);
    let part = json!({ "name": "c", "from": "mix", "source": "config", "path": "$.levels" });
    assert_eq!(
        context(part).unwrap(),
        json!({ "c": [0.25, 0.5, 0.125, 1.0] })
    );
    let control = json!({ "name": "c", "from": "mix", "source": "control", "key": "level.1" });
    assert_eq!(context(control).unwrap(), json!({ "c": 0.5 }));
    let controls = json!({ "name": "c", "from": "mix", "source": "controls",
                           "keys": ["level.*", "master", "absent"] });
    assert_eq!(
        context(controls).unwrap(),
        json!({ "c": { "level.0": 0.25, "level.1": 0.5, "level.2": 0.125, "level.3": 1.0,
                       "master": 0.75 } })
    );
}

#[test]
fn a_binding_that_cannot_be_read_says_why() {
    for (binding, expected) in [
        (json!({}), "missing name"),
        (json!({ "name": "c" }), "'c' missing from"),
        (json!({ "name": "c", "from": "mix" }), "'c' missing source"),
        (
            json!({ "name": "c", "from": "mix", "source": "ports" }),
            "source 'ports'",
        ),
        (
            json!({ "name": "c", "from": "gone", "source": "config" }),
            "module 'gone'",
        ),
        (
            json!({ "name": "c", "from": "mix", "source": "config", "path": "levels.x" }),
            "'levels.x' not found on 'mix'",
        ),
        (
            json!({ "name": "c", "from": "mix", "source": "control" }),
            "'c' missing key",
        ),
        (
            json!({ "name": "c", "from": "mix", "source": "control", "key": "gone" }),
            "gone",
        ),
        (
            json!({ "name": "c", "from": "mix", "source": "controls" }),
            "'c' missing keys",
        ),
    ] {
        let error = context(binding).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
    }
}

#[test]
fn a_packet_holds_the_prompts_the_history_and_the_graph_only_when_asked() {
    let asked = json!({ "response": { "format": "json" } });
    let bare = packet(asked).unwrap();
    assert_eq!(
        bare,
        json!({
            "module_id": "agent",
            "system": "s",
            "task": "p",
            "context": {},
            "history": ["earlier"],
            "response": { "format": "json" }
        })
    );
    let graph = &packet(json!({ "include_graph_summary": true })).unwrap()["graph"];
    assert_eq!(graph["modules"][0], json!({ "id": "mix", "type": "mixer" }));
    assert_eq!(
        graph["connections"],
        json!([{ "from": "mix:audio_left", "to": "dac:audio" }])
    );
}

#[test]
fn a_history_limit_reads_a_whole_number_however_it_is_spelled() {
    let turns = |value: Value| {
        history_limits(&json!({ "history_limits": { "max_turns": value } })).max_turns
    };
    assert_eq!(turns(json!(2)), 2);
    assert_eq!(turns(json!(2.0)), 2);
    // No whole number: the default.
    assert_eq!(turns(json!(2.5)), 6);
    assert_eq!(turns(json!("2")), 6);
}

#[test]
fn the_oldest_history_is_dropped_first_to_meet_both_limits() {
    let trimmed = |max_turns, max_chars| {
        let mut history = vec![json!("aa"), json!("bb"), json!("cc")];
        trim_history(
            &mut history,
            &HistoryLimits {
                max_turns,
                max_chars,
            },
        );
        history
    };
    assert_eq!(trimmed(3, 100).len(), 3);
    assert_eq!(trimmed(2, 100), [json!("bb"), json!("cc")]);
    // `["bb","cc"]` is 11 characters.
    assert_eq!(trimmed(3, 11), [json!("bb"), json!("cc")]);
    assert_eq!(trimmed(3, 10), [json!("cc")]);
    assert!(trimmed(3, 1).is_empty());
    assert!(trimmed(0, 100).is_empty());
}
