//! Values and calls between Rust and a script's JavaScript context.

use std::fmt::Display;

use boa_engine::{Context, JsError, JsResult, JsString, JsValue, NativeFunction, Source};

use crate::invention::orchestration::EventSinkSlot;
use crate::invention::RuntimeController;
use crate::rpc::ControlTiming;
use crate::{ControlValue, RpcEvent, RpcEventPayload};

/// Which of the process's streams a console method writes to.
#[derive(Clone, Copy)]
pub(super) enum ConsoleSink {
    Stdout,
    Stderr,
}

/// A script function that calls `call` with its arguments.
pub(super) fn native_fn(
    call: impl Fn(&[JsValue], &mut Context) -> JsResult<JsValue> + Send + 'static,
) -> NativeFunction {
    // SAFETY: a closure must not capture anything the engine's garbage
    // collector traces, as it cannot see inside one. Traced values are held
    // by `Gc` pointers, which are not `Send`, so a `Send` closure has none.
    unsafe { NativeFunction::from_closure(move |_this, args, context| call(args, context)) }
}

/// The console method `level`: prints its arguments to `stream`, and emits
/// them as an event so a conducting agent's narration reaches its host.
pub(super) fn console_fn(
    module_id: &str,
    stream: ConsoleSink,
    level: &'static str,
    event_sink: &EventSinkSlot,
) -> NativeFunction {
    let module_id = module_id.to_string();
    let event_sink = event_sink.clone();
    native_fn(move |args, context| {
        let words = (args.iter())
            .map(|arg| Ok(arg.to_string(context)?.to_std_string_escaped()))
            .collect::<JsResult<Vec<_>>>()?;
        let message = words.join(" ");
        match stream {
            ConsoleSink::Stdout => println!("[{module_id} {level}] {message}"),
            ConsoleSink::Stderr => eprintln!("[{module_id} {level}] {message}"),
        }
        emit_agent_activity(&event_sink, &module_id, level, &message);
        Ok(JsValue::undefined())
    })
}

/// Emits a code module's console line to the installed event sink, if any.
fn emit_agent_activity(event_sink: &EventSinkSlot, module_id: &str, level: &str, message: &str) {
    let sink = event_sink.lock().unwrap().clone();
    if let Some(sink) = sink {
        sink.emit(RpcEvent::new(RpcEventPayload::AgentActivity {
            module_id: module_id.to_string(),
            activity: format!("[{level}] {message}"),
        }));
    }
}

/// Calls the function `name` of what the script returned, or of its globals;
/// `false` when neither has one.
pub(super) fn call_hook(name: &str, context: &mut Context) -> Result<bool, String> {
    let escaped = name.replace('\\', "\\\\").replace('\'', "\\'");
    context
        .eval(Source::from_bytes(
            format!(
                r#"(() => {{
                    let __fugue_hook;
                    if (
                        typeof __fugue_result === 'object' &&
                        __fugue_result !== null &&
                        typeof __fugue_result['{escaped}'] === 'function'
                    ) {{
                        __fugue_hook = __fugue_result['{escaped}'];
                    }} else if (typeof globalThis['{escaped}'] === 'function') {{
                        __fugue_hook = globalThis['{escaped}'];
                    }}

                    if (typeof __fugue_hook === 'function') {{
                        __fugue_hook();
                        return true;
                    }}

                    return false;
                }})()"#
            )
            .as_bytes(),
        ))
        .map_err(|err| err.to_string())
        .map(|value| value.to_boolean())
}

pub(super) fn string_arg(
    value: Option<&JsValue>,
    context: &mut Context,
    name: &str,
) -> JsResult<String> {
    let value = value.ok_or_else(|| js_err(format!("missing {}", name)))?;
    value
        .to_string(context)
        .map(|value| value.to_std_string_escaped())
}

pub(super) fn optional_string_arg(
    value: Option<&JsValue>,
    context: &mut Context,
) -> JsResult<Option<String>> {
    match value {
        None => Ok(None),
        Some(value) if value.is_undefined() || value.is_null() => Ok(None),
        Some(value) => value
            .to_string(context)
            .map(|value| Some(value.to_std_string_escaped())),
    }
}

pub(super) fn json_arg(
    value: Option<&JsValue>,
    context: &mut Context,
) -> JsResult<serde_json::Value> {
    match value {
        None => Ok(serde_json::Value::Null),
        Some(value) => Ok(value.to_json(context)?.unwrap_or(serde_json::Value::Null)),
    }
}

pub(super) fn control_from_js(
    value: Option<&JsValue>,
    context: &mut Context,
) -> JsResult<ControlValue> {
    let value = value.ok_or_else(|| js_err("missing control value"))?;
    match value.to_json(context)?.unwrap_or(serde_json::Value::Null) {
        serde_json::Value::Bool(value) => Ok(ControlValue::Bool(value)),
        serde_json::Value::Number(value) => Ok(crate::traits::exact_number::json_number(&value)),
        serde_json::Value::String(value) => Ok(ControlValue::String(value)),
        _ => Err(js_err("control value must be boolean, number, or string")),
    }
}

pub(super) fn control_to_js(value: ControlValue) -> JsValue {
    match value {
        ControlValue::Bool(value) => JsValue::from(value),
        ControlValue::Number(value) => JsValue::from(value),
        ControlValue::String(value) => JsValue::from(JsString::from(value)),
    }
}

pub(super) fn json_to_js(value: &serde_json::Value, context: &mut Context) -> JsResult<JsValue> {
    JsValue::from_json(value, context)
}

/// `error`'s text as a value a script can catch.
pub(super) fn js_err(error: impl Display) -> JsError {
    JsError::from_opaque(JsValue::from(JsString::from(error.to_string())))
}

pub(super) fn set_status(controller: &RuntimeController, module_id: &str, status: &str) {
    let _ = controller.snapshot.set_control_transient(
        module_id,
        "status",
        ControlValue::String(status.to_string()),
    );
}

pub(super) fn clear_error(controller: &RuntimeController, module_id: &str) {
    let _ = controller.snapshot.set_control_transient(
        module_id,
        "last_error",
        ControlValue::String(String::new()),
    );
}

pub(super) fn set_error(controller: &RuntimeController, module_id: &str, error: &str) {
    set_status(controller, module_id, "error");
    let _ = controller.snapshot.set_control_transient(
        module_id,
        "last_error",
        ControlValue::String(error.to_string()),
    );
}

/// A `setControl` write's optional fourth argument, `{ when, ttl_ms }` in
/// the wire's terms (see [`ControlTiming`]): when it applies,
/// and how long it may wait. Left out, or `undefined`, it applies at once.
pub(super) fn timing_arg(
    value: Option<&JsValue>,
    context: &mut Context,
) -> JsResult<ControlTiming> {
    let json = json_arg(value, context)?;
    if json.is_null() {
        return Ok(Default::default());
    }
    let known = ["when", "ttl_ms"];
    if let Some(unknown) = (json.as_object().into_iter().flat_map(|o| o.keys()))
        .find(|key| !known.contains(&key.as_str()))
    {
        return Err(js_err(format!(
            "setControl timing takes `when` and `ttl_ms`, not `{unknown}`"
        )));
    }
    serde_json::from_value(json).map_err(|err| js_err(format!("setControl timing: {err}")))
}
