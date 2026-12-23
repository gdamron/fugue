//! What a script gets from `graph` and `console`, and catches from them.

use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use boa_engine::{js_string, property::Attribute, Context, Source};
use serde_json::{json, Value};

use super::install_api;
use crate::module_workers::Stopped;
use crate::scripting::native::js_interop::call_hook;
use crate::test_support::WAIT_TIMEOUT;
use crate::{ControlValue, Invention, InventionBuilder, NullBackend, RunningInvention};

/// A script's context over a running piece of one oscillator, `osc`.
struct Script {
    running: RunningInvention,
    stopped: Stopped,
    context: Context,
}

impl Script {
    fn new() -> Self {
        let document = json!({
            "version": "1.0.0",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "frequency": 220 } },
                { "id": "dac", "type": "dac" }
            ],
            "connections": []
        });
        let piece = Invention::from_json(&document.to_string()).unwrap();
        let (runtime, _) = InventionBuilder::new(48_000).build(piece).unwrap();
        let running = (runtime.start_with_backend(NullBackend::new(48_000))).unwrap();
        let mut context = Context::default();
        let stopped = Stopped::default();
        install_api("code", &running.controller(), &stopped, &mut context).unwrap();
        Self {
            running,
            stopped,
            context,
        }
    }

    /// What `code` comes to, or what it throws, as text.
    fn run(&mut self, code: &str) -> Result<Value, String> {
        let value = self.context.eval(Source::from_bytes(code));
        let value = value.map_err(|err| err.to_string())?;
        let json = value.to_json(&mut self.context).unwrap();
        Ok(json.unwrap_or(Value::Null))
    }
}

#[test]
fn a_script_reads_and_edits_the_graph() {
    let mut script = Script::new();
    let ids = "graph.listModules().map(module => module.id)";
    assert_eq!(script.run(ids), Ok(json!(["osc", "dac"])));
    assert_eq!(script.run("graph.moduleId"), Ok(json!("code")));
    let of_one = "graph.listControls('osc').map(listed => listed.module_id)";
    assert_eq!(script.run(of_one), Ok(json!(["osc"])));
    let of_all = "graph.listControls().length === graph.listControls(null).length";
    assert_eq!(script.run(of_all), Ok(json!(true)));

    let added = "graph.addModule('lfo', 'lfo', { rate: 2 });
                 graph.connect('osc', 'audio', 'dac', 'audio');
                 [graph.getControl('lfo', 'rate'), graph.listConnections().length]";
    assert_eq!(script.run(added), Ok(json!([2, 1])));
    let removed = "graph.disconnect('osc', 'audio', 'dac', 'audio');
                   graph.removeModule('lfo');
                   [graph.listModules().length, graph.listConnections().length]";
    assert_eq!(script.run(removed), Ok(json!([2, 0])));
}

#[test]
fn a_control_is_written_as_the_kind_the_script_gives() {
    let mut script = Script::new();
    script
        .run("graph.setControl('osc', 'frequency', 330)")
        .unwrap();
    let waveform =
        "graph.setControl('osc', 'waveform', 'square'); graph.getControl('osc', 'waveform')";
    assert_eq!(script.run(waveform), Ok(json!("square")));
    let frequency = script.running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(330.0));
}

#[test]
fn a_call_that_cannot_be_made_throws_its_reason() {
    let mut script = Script::new();
    for (call, reason) in [
        ("graph.getControl()", "missing module_id"),
        ("graph.getControl('osc')", "missing key"),
        ("graph.getControl('gone', 'frequency')", "gone"),
        (
            "graph.setControl('osc', 'frequency')",
            "missing control value",
        ),
        (
            "graph.setControl('osc', 'frequency', [1])",
            "must be boolean, number, or string",
        ),
        (
            "graph.setControl('osc', 'frequency', 1, { wen: 1 })",
            "not `wen`",
        ),
        (
            "graph.setControl('osc', 'frequency', 1, { ttl_ms: 'soon' })",
            "setControl timing",
        ),
        ("graph.addModule('x')", "missing module_type"),
        ("graph.addModule('x', 'no-such-type')", "no-such-type"),
        ("graph.connect('osc', 'audio', 'dac')", "missing to_port"),
        ("graph.removeModule()", "missing module_id"),
        ("graph.fetch('not a url')", "bad URL"),
        (
            "console.log({ toString() { throw 'unprintable' } })",
            "unprintable",
        ),
    ] {
        let error = script.run(call).expect_err(call);
        assert!(error.contains(reason), "{call}: {error}");
        let caught = script.run(&format!(
            "try {{ {call} }} catch (error) {{ String(error) }}"
        ));
        assert!(caught.unwrap().as_str().unwrap().contains(reason), "{call}");
    }
}

#[test]
fn a_fetch_that_gets_no_reply_holds_up_no_stop() {
    let mut script = Script::new();
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let fetch = format!("graph.fetch('http://{}')", service.local_addr().unwrap());
    let stopped = script.stopped.clone();
    let (ending, ended) = mpsc::channel::<()>();
    thread::spawn(move || {
        let _asked = service.accept().unwrap();
        stopped.set();
        // Hangs up at last, for a fetch that waits on.
        let _ = ended.recv_timeout(WAIT_TIMEOUT);
    });
    script.run(&fetch).unwrap_err();
    drop(ending);
}

#[test]
fn a_stopped_script_that_tries_a_fetch_again_ends_without_sending_one() {
    let mut script = Script::new();
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", service.local_addr().unwrap());
    script.stopped.set();
    let retries = format!(
        "for (let tried = 0; tried < 3; tried++) {{
             try {{ graph.fetch('{url}') }} catch (error) {{}} finally {{ continue }}
         }}"
    );
    script.run(&retries).unwrap_err();
    service.set_nonblocking(true).unwrap();
    let asked = service.accept().map(drop).unwrap_err();
    assert_eq!(asked.kind(), ErrorKind::WouldBlock);
}

#[test]
fn a_hook_is_the_scripts_result_before_its_global() {
    let mut script = Script::new();
    script
        .run("var called = []; function tick() { called.push('global') }; function reset() { throw 'no' }")
        .unwrap();
    let result =
        r#"({ tick() { called.push('returned') }, "it's\\\n": () => called.push('quoted') })"#;
    let context = &mut script.context;
    assert_eq!(call_hook("tick", context), Ok(true));
    let returned = context.eval(Source::from_bytes(result)).unwrap();
    context
        .register_global_property(js_string!("__fugue_result"), returned, Attribute::all())
        .unwrap();
    assert_eq!(call_hook("tick", context), Ok(true));
    assert_eq!(call_hook("it's\\\n", context), Ok(true));
    assert_eq!(call_hook("called", context), Ok(false), "not a function");
    assert_eq!(call_hook("absent", context), Ok(false));
    assert!(call_hook("reset", context).unwrap_err().contains("no"));
    let called = script.run("called").unwrap();
    assert_eq!(called, json!(["global", "returned", "quoted"]));
}
