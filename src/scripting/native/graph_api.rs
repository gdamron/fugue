//! The `graph` and `console` objects a script reaches the invention through.

use boa_engine::error::RuntimeLimitError;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue};
use serde_json::json;

use super::js_interop::{
    console_fn, control_from_js, control_to_js, js_err, json_arg, json_to_js, native_fn,
    optional_string_arg, string_arg, timing_arg, ConsoleSink,
};
use crate::control_request::Source;
use crate::invention::declared::WriteOptions;
use crate::invention::runtime::control_timing::timing_time;
use crate::invention::RuntimeController;
use crate::module_workers::Stopped;
use crate::rpc::ControlWhen;
use crate::{ControlWriteIntent, GraphCommandError};

type GraphFn = fn(&RuntimeController, &[JsValue], &mut Context) -> JsResult<JsValue>;

/// The methods of `graph` but `fetch`: name, argument count and body.
const GRAPH: [(&str, usize, GraphFn); 10] = [
    ("status", 0, status),
    ("listModules", 0, list_modules),
    ("listConnections", 0, list_connections),
    ("listControls", 1, list_controls),
    ("getControl", 2, get_control),
    ("setControl", 4, set_control),
    ("addModule", 3, add_module),
    ("removeModule", 1, remove_module),
    ("connect", 4, connect),
    ("disconnect", 4, disconnect),
];

/// The methods of `console`, and where each writes.
const CONSOLE: [(&str, ConsoleSink); 5] = [
    ("log", ConsoleSink::Stdout),
    ("info", ConsoleSink::Stdout),
    ("warn", ConsoleSink::Stderr),
    ("error", ConsoleSink::Stderr),
    ("debug", ConsoleSink::Stdout),
];

/// Installs both objects as globals of `module_id`'s script, which a `fetch`
/// ends once it is `stopped`.
pub(super) fn install_api(
    module_id: &str,
    controller: &RuntimeController,
    stopped: &Stopped,
    context: &mut Context,
) -> Result<(), String> {
    let mut graph = ObjectInitializer::new(context);
    for (name, args, call) in GRAPH {
        let controller = controller.clone();
        let function = native_fn(move |args, context| call(&controller, args, context));
        graph.function(function, JsString::from(name), args);
    }
    let stopped = stopped.clone();
    let fetch = native_fn(move |args, context| fetch(&stopped, args, context));
    graph.function(fetch, js_string!("fetch"), 1);
    let module_id_js = JsString::from(module_id);
    let graph = graph
        .property(js_string!("moduleId"), module_id_js, Attribute::all())
        .build();

    let mut console = ObjectInitializer::new(context);
    for (level, sink) in CONSOLE {
        let function = console_fn(module_id, sink, level, &controller.snapshot.event_sink);
        console.function(function, JsString::from(level), 0);
    }
    let console = console.build();

    for (name, object) in [("graph", graph), ("console", console)] {
        context
            .register_global_property(JsString::from(name), object, Attribute::all())
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn status(
    controller: &RuntimeController,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    json_to_js(&json!(controller.snapshot.status()), context)
}

fn list_modules(
    controller: &RuntimeController,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    json_to_js(&json!(controller.snapshot.list_modules()), context)
}

fn list_connections(
    controller: &RuntimeController,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    json_to_js(&json!(controller.snapshot.list_connections()), context)
}

fn list_controls(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let module_id = optional_string_arg(args.first(), context)?;
    let listed = controller
        .snapshot
        .list_controls(module_id.as_deref())
        .map_err(js_err)?;
    let listed = (listed.into_iter())
        .map(|(module_id, controls)| json!({ "module_id": module_id, "controls": controls }))
        .collect();
    json_to_js(&serde_json::Value::Array(listed), context)
}

fn get_control(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let module_id = string_arg(args.first(), context, "module_id")?;
    let key = string_arg(args.get(1), context, "key")?;
    let value = (controller.snapshot.get_control(&module_id, &key)).map_err(js_err)?;
    Ok(control_to_js(value))
}

/// What a dropped press returns for its request, which no request is named:
/// a write following it, such as the release of its key, is dropped too.
const DROPPED: &str = "dropped";

/// Returns the write's request, for a later write to follow
/// (`after_request`), or [`DROPPED`].
fn set_control(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let module_id = string_arg(args.first(), context, "module_id")?;
    let key = string_arg(args.get(1), context, "key")?;
    let value = control_from_js(args.get(2), context)?;
    let timing = timing_arg(args.get(3), context)?;
    let dropped = || Ok(JsValue::from(js_string!(DROPPED)));
    if matches!(&timing.when, Some(ControlWhen::AfterRequest { request, .. }) if request == DROPPED)
    {
        return dropped();
    }
    let samples = |ms: u64| ms.saturating_mul(u64::from(controller.sample_rate)) / 1000;
    // A conducting script performs: its writes are live gestures, not the
    // invention's new starting state, so they stay out of the retained
    // document and out of the authoring revision. It ranks as a script,
    // below a person's or an agent's write.
    let options = WriteOptions {
        ttl: timing.ttl_ms.map(samples),
        time: timing_time(&timing).map_err(js_err)?,
        ..WriteOptions::performed(Source::Script)
    };
    let perform = ControlWriteIntent::Perform;
    let taken = (controller.snapshot).submit_control(&module_id, &key, value, perform, options);
    let ack = match taken {
        // A script ticks on while its piece is paused: a key it presses
        // then is dropped, which is no failure of the script's.
        Err(GraphCommandError::Paused(_)) => return dropped(),
        taken => taken.map_err(js_err)?,
    };
    Ok(ack.request.map_or(JsValue::undefined(), |id| {
        JsValue::from(JsString::from(id.0.to_string()))
    }))
}

fn add_module(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let module_id = string_arg(args.first(), context, "module_id")?;
    let module_type = string_arg(args.get(1), context, "module_type")?;
    let config = json_arg(args.get(2), context)?;
    controller
        .add_module(&module_id, &module_type, &config)
        .map_err(js_err)?;
    Ok(JsValue::undefined())
}

fn remove_module(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let module_id = string_arg(args.first(), context, "module_id")?;
    controller.remove_module(&module_id).map_err(js_err)?;
    Ok(JsValue::undefined())
}

/// A cable that is there already is left as it is: a script's `init` runs
/// again when its module restarts, over the cables it made.
fn connect(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let [from, from_port, to, to_port] = cable_args(args, context)?;
    match controller.connect(&from, &from_port, &to, &to_port) {
        Ok(()) | Err(GraphCommandError::AlreadyConnected(_)) => Ok(JsValue::undefined()),
        Err(error) => Err(js_err(error)),
    }
}

fn disconnect(
    controller: &RuntimeController,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let [from, from_port, to, to_port] = cable_args(args, context)?;
    controller
        .disconnect(&from, &from_port, &to, &to_port)
        .map_err(js_err)?;
    Ok(JsValue::undefined())
}

/// The two ends of a connection, in the order `connect` takes them.
fn cable_args(args: &[JsValue], context: &mut Context) -> JsResult<[String; 4]> {
    Ok([
        string_arg(args.first(), context, "from")?,
        string_arg(args.get(1), context, "from_port")?,
        string_arg(args.get(2), context, "to")?,
        string_arg(args.get(3), context, "to_port")?,
    ])
}

fn fetch(stopped: &Stopped, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = string_arg(args.first(), context, "url")?;
    let answer = stopped.or_result(move || {
        let mut response = crate::http::get(&url)?;
        let status = response.status().as_u16();
        crate::http::read_text(response.body_mut()).map(|text| (status, text))
    });
    // Not to be caught, or a script that tries again would never end.
    let answer = answer.ok_or(RuntimeLimitError::LoopIteration)?;
    let (status, text) = answer.map_err(js_err)?;
    let reply = json!({ "ok": status < 400, "status": status, "text": text });
    json_to_js(&reply, context)
}

#[cfg(test)]
#[path = "graph_api_tests.rs"]
mod tests;
