//! The `agent` module in a running invention: its requests, what an answer
//! writes, its telemetry, and its end. The worker runs on its own thread, so
//! each wait renders blocks until what it waits for shows.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use fugue::{AgentControls, ControlSurface, ControlValue, Invention, InventionBuilder};
use fugue::{InventionHandles, InventionRuntime, RunningInvention};
use serde_json::{json, Value};

#[path = "support/pump.rs"]
mod pump;

use pump::{Pump, RATE};

/// A running piece with the module `agent`.
struct Piece {
    running: RunningInvention,
    pump: Pump,
    agent: AgentControls,
}

fn build(invention: Invention) -> (InventionRuntime, InventionHandles) {
    InventionBuilder::new(RATE).build(invention).unwrap()
}

impl Piece {
    fn start((runtime, handles): (InventionRuntime, InventionHandles)) -> Piece {
        let agent = handles.get("agent.controls").unwrap();
        let (running, pump) = pump::start(runtime);
        Piece {
            running,
            pump,
            agent,
        }
    }

    /// Renders until `done`. The limit is for a worker that never gets
    /// there, not a time it should keep to.
    fn wait_until(&self, what: &str, done: impl Fn(&Piece) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(self) {
            assert!(Instant::now() < deadline, "never happened: {what}");
            self.pump.render(1);
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn text(&self, module: &str, key: &str) -> String {
        match self.running.get_control(module, key).unwrap() {
            ControlValue::String(text) => text,
            other => panic!("{module}.{key} is not text: {other:?}"),
        }
    }

    fn json(&self, module: &str, key: &str) -> Value {
        serde_json::from_str(&self.text(module, key)).unwrap()
    }

    fn requests(&self) -> f32 {
        let count = self.running.get_control("agent", "request_count").unwrap();
        count.as_number().unwrap()
    }

    /// Waits until the agent has completed `requests` requests and rests.
    fn wait_for_requests(&self, requests: f32) {
        self.wait_until(&format!("request {requests}"), |piece| {
            piece.requests() >= requests && piece.text("agent", "status") == "idle"
        });
    }

    /// Asserts the agent has completed `requests` requests and has no other
    /// waiting. A reset is claimed ahead of a waiting trigger, so once it
    /// shows, a stray trigger is served by itself. The request made here
    /// carries a prompt of its own, so it is that one the count is read
    /// after.
    fn assert_settled_at(&self, requests: f32) {
        self.wait_for_requests(requests);
        let reset = ControlValue::Bool(true);
        self.running.set_control("agent", "reset", reset).unwrap();
        self.wait_until("the reset", |piece| {
            piece.text("agent", "history") == "[]" || piece.requests() > requests
        });
        let marker = ControlValue::String("settled?".into());
        self.running.set_control("agent", "prompt", marker).unwrap();
        self.agent.increment_trigger();
        self.wait_until("the marked request", |piece| {
            piece.text("agent", "history").contains("settled?")
                && piece.text("agent", "status") == "idle"
        });
        assert_eq!(self.requests(), requests + 1.0, "a request nobody made");
    }
}

/// A sequencer and an agent whose canned answer holds a pattern of three
/// steps, applied as `apply` says.
fn pattern_agent(apply: Value) -> Invention {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "bass_seq", "type": "step_sequencer", "config": {
                "root_note": 36,
                "step_count": 4,
                "pattern": [{ "note": 0 }, { "note": null }, { "note": 7 }, { "note": 5 }]
            } },
            { "id": "agent", "type": "agent", "config": {
                "backend": "test:response",
                "prompt": "Generate a variation of the current motif.",
                "include_graph_summary": true,
                "context": [{
                    "name": "current_motif", "from": "bass_seq",
                    "source": "config", "path": "pattern"
                }],
                "response": {
                    "format": "json",
                    "kind": "pattern_variation",
                    "schema_ref": "fugue.step_pattern.v1"
                },
                "test_response": {
                    "kind": "pattern_variation",
                    "summary": "test variation",
                    "payload": { "pattern": [
                        { "note": 0, "gate_length": 0.75 },
                        { "note": 3, "gate_length": 0.5 },
                        { "note": null }
                    ] },
                    "confidence": 1.0,
                    "warnings": []
                },
                "apply": apply
            } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    serde_json::from_value(document).unwrap()
}

/// Writes the answer's pattern to the sequencer.
fn apply_pattern() -> Value {
    json!({
        "from": "$.payload.pattern", "to": "bass_seq",
        "control": "pattern", "type": "json_string"
    })
}

#[test]
fn agent_trigger_applies_step_pattern_response() {
    let piece = Piece::start(build(pattern_agent(json!([apply_pattern()]))));
    piece.agent.increment_trigger();
    piece.wait_for_requests(1.0);

    let pattern = piece.json("bass_seq", "pattern");
    assert_eq!(pattern.as_array().unwrap().len(), 3);
    assert_eq!(pattern[1]["note"], 3);
    piece.running.stop();
}

#[test]
fn agent_apply_preflights_all_paths_before_writing() {
    let missing = json!({
        "from": "$.payload.missing", "to": "bass_seq",
        "control": "step_count", "type": "number"
    });
    let piece = Piece::start(build(pattern_agent(json!([apply_pattern(), missing]))));
    piece.agent.increment_trigger();
    piece.wait_until("the apply error", |piece| {
        let error = piece.text("agent", "last_error");
        error.contains("apply path '$.payload.missing' not found")
    });

    piece.pump.render(1);
    let pattern = piece.json("bass_seq", "pattern");
    assert_eq!(pattern.as_array().unwrap().len(), 4);
    assert_eq!(pattern[1]["note"], Value::Null);
    piece.running.stop();
}

#[test]
fn named_local_harness_reports_missing_command_cleanly() {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "agent", "type": "agent", "config": {
                "backend": "local:__missing_harness_for_test__", "prompt": "test"
            } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    let piece = Piece::start(build(serde_json::from_value(document).unwrap()));
    piece.agent.increment_trigger();
    piece.wait_until("the backend error", |piece| {
        let error = piece.text("agent", "last_error");
        error.contains("unknown local agent harness")
    });
    piece.running.stop();
}

/// An agent that answers every trigger with a canned JSON response, keeping
/// at most `max_turns` of history.
fn echo_agent(max_turns: u64) -> Invention {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "agent", "type": "agent", "config": {
                "backend": "test:response",
                "prompt": "Answer.",
                "system_prompt": "You answer.",
                "history_limits": { "max_turns": max_turns },
                "response": { "format": "json" },
                "test_response": {
                    "kind": "echo",
                    "summary": "an echo",
                    "payload": {},
                    "confidence": 1.0,
                    "warnings": []
                }
            } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": []
    });
    serde_json::from_value(document).unwrap()
}

#[test]
fn agent_telemetry_is_read_only_through_set_control() {
    let piece = Piece::start(build(echo_agent(6)));
    piece.agent.increment_trigger();
    piece.wait_for_requests(1.0);

    let running = &piece.running;
    assert_eq!(
        piece.json("agent", "last_parsed_response")["summary"],
        "an echo"
    );
    for (key, value) in [
        ("status", ControlValue::String("written".into())),
        ("last_error", ControlValue::String("written".into())),
        ("last_response", ControlValue::String("written".into())),
        ("last_parsed_response", ControlValue::String("{}".into())),
        ("history", ControlValue::String("[]".into())),
        ("last_apply_error", ControlValue::String("written".into())),
        ("request_count", ControlValue::Number(99.0)),
    ] {
        let before = running.get_control("agent", key).unwrap();
        let refusal = running.set_control("agent", key, value).unwrap_err();
        assert!(
            refusal.to_string().contains("is read-only"),
            "{key}: {refusal}"
        );
        assert_eq!(running.get_control("agent", key).unwrap(), before, "{key}");
    }
    // Parameters stay writable.
    running
        .set_control("agent", "cooldown", ControlValue::Number(0.5))
        .unwrap();
    piece.running.stop();
}

#[test]
fn history_limits_bound_the_history() {
    let piece = Piece::start(build(echo_agent(1)));
    for request in [1.0, 2.0] {
        piece.agent.increment_trigger();
        piece.wait_for_requests(request);
    }

    let history = piece.json("agent", "history");
    assert_eq!(history.as_array().unwrap().len(), 1, "{history}");
    assert_eq!(history[0]["request"]["system"], "You answer.");
    piece.running.stop();
}

#[test]
fn a_trigger_write_runs_one_request() {
    let piece = Piece::start(build(echo_agent(6)));
    piece
        .running
        .set_control("agent", "trigger", ControlValue::Bool(true))
        .unwrap();
    piece.assert_settled_at(1.0);
    piece.running.stop();
}

#[test]
fn a_reload_runs_no_request() {
    let mut piece = Piece::start(build(echo_agent(6)));
    piece
        .running
        .set_control("agent", "trigger", ControlValue::Bool(true))
        .unwrap();
    piece.wait_for_requests(1.0);

    // Saved and reloaded, and reloaded with a hand-written trigger key:
    // neither fires the agent.
    let saved = piece.running.document().unwrap();
    piece.running.reload(saved).unwrap();
    let mut written = echo_agent(6);
    written.modules[0].config["trigger"] = json!(true);
    piece.running.reload(written).unwrap();
    piece.assert_settled_at(1.0);
    piece.running.stop();
}

#[test]
fn a_trigger_written_before_the_agent_starts_is_served() {
    let built = build(echo_agent(6));
    // Held while the agent builds, it fires as the agent first runs, which
    // may be before its worker first looks.
    let agent: AgentControls = built.1.get("agent.controls").unwrap();
    agent
        .set_control("trigger", ControlValue::Bool(true))
        .unwrap();
    let piece = Piece::start(built);
    piece.assert_settled_at(1.0);
    piece.running.stop();
}

#[cfg(unix)]
#[test]
fn stopping_kills_a_local_command_that_never_exits() {
    let document = json!({
        "version": "1.0.0",
        "modules": [{
            "id": "agent",
            "type": "agent",
            "config": { "backend": "local_command", "command": "sleep", "args": ["600"] },
        }, { "id": "dac", "type": "dac" }],
        "connections": []
    });
    let piece = Piece::start(build(serde_json::from_value(document).unwrap()));
    piece.agent.increment_trigger();
    piece.wait_until("the request", |piece| {
        piece.text("agent", "status") == "requesting"
    });
    // Stopping waits for the worker, which waits for its command: on a
    // thread of its own, so a command left running fails the test.
    let (stopped, stops) = mpsc::channel();
    thread::spawn(move || {
        piece.running.stop();
        stopped.send(()).unwrap();
    });
    let stops = stops.recv_timeout(Duration::from_secs(30));
    assert!(stops.is_ok(), "the command outlives the piece");
}
