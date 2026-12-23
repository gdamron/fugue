//! The programs and services that answer an agent's requests.

use serde_json::{json, Value};

use super::controls::{string_config, whole};
use crate::module_workers::Stopped;

mod command;
mod watched;

use command::{check_available, run_command};

/// A backend's answer, and who gave it.
#[derive(Clone, Debug)]
pub(super) struct BackendResult {
    pub(super) text: String,
    pub(super) backend: String,
    pub(super) model: Option<String>,
}

/// A local agent program and how to ask it one question.
#[derive(Clone, Copy, Debug)]
struct LocalHarness {
    name: &'static str,
    command: &'static str,
    build_args: fn(&Value, &Value) -> Vec<String>,
}

/// Dispatches a request packet to the configured backend.
///
/// `test:*` backends are deterministic in-process fakes for tests,
/// `local_command` reads config-defined commands over stdin/stdout,
/// `local:*` uses named local harness presets such as `local:claude` or
/// `local:codex`, and provider backends use API keys from the environment.
/// Once `stopped` is set, nothing is asked: a local command is killed and a
/// provider's reply is no longer waited for.
pub(super) fn call_backend(
    backend: &str,
    config: &Value,
    packet: &Value,
    stopped: &Stopped,
) -> Result<BackendResult, String> {
    if stopped.is_set() {
        return Err("the agent was stopped".to_string());
    }
    if backend.starts_with("test:") {
        let text = match config.get("test_response") {
            Some(Value::String(text)) => text.clone(),
            Some(value) => value.to_string(),
            None => packet.to_string(),
        };
        // A fake answers as the model it was asked for, so a history shows
        // which one a request named.
        return Ok(BackendResult {
            text,
            backend: backend.to_string(),
            model: string_config(config, "model"),
        });
    }

    if let Some(harness) = backend.strip_prefix("local:") {
        return call_local_harness_backend(harness, config, packet, stopped);
    }
    match backend {
        "local_command" => call_local_command(config, packet, stopped),
        "openai" | "anthropic" | "provider_api" => {
            call_provider_api(backend, config, packet, stopped)
        }
        other => Err(format!("unknown agent backend '{}'", other)),
    }
}

/// Answers a request in a render whose agent backends are stubbed (see
/// [`super::AgentManager::set_stubbed`]): always refused, naming the backend that
/// was not contacted.
pub(super) fn stubbed_backend(backend: &str) -> Result<BackendResult, String> {
    Err(format!(
        "agent backends are stubbed in this render; '{backend}' was not contacted"
    ))
}

fn call_local_command(
    config: &Value,
    packet: &Value,
    stopped: &Stopped,
) -> Result<BackendResult, String> {
    let command = config
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| "local_command backend requires config.command".to_string())?;
    let args: Vec<String> = match config.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(args) => serde_json::from_value(args.clone())
            .map_err(|_| "local_command backend expects config.args to be an array of text")?,
    };
    let text = run_command(command, &args, Some(&packet.to_string()), stopped)?;
    Ok(BackendResult {
        text,
        backend: "local_command".to_string(),
        model: None,
    })
}

fn call_local_harness_backend(
    harness_name: &str,
    config: &Value,
    packet: &Value,
    stopped: &Stopped,
) -> Result<BackendResult, String> {
    if harness_name == "auto" {
        let mut tried = Vec::new();
        for harness in local_harnesses().iter().copied() {
            match check_available(harness.command, stopped) {
                Ok(()) => {
                    eprintln!("[agent] auto-selected harness '{}'", harness.name);
                    return call_local_harness(harness, config, packet, stopped);
                }
                Err(why) if stopped.is_set() => return Err(why),
                Err(why) => {
                    eprintln!("[agent] harness '{}' unavailable ({why})", harness.name);
                    tried.push(format!("{}: {why}", harness.name));
                }
            }
        }
        let tried = tried.join(", ");
        return Err(format!(
            "no supported local agent command found (tried {tried})"
        ));
    }

    let harness = local_harnesses()
        .iter()
        .copied()
        .find(|harness| harness.name == harness_name)
        .ok_or_else(|| format!("unknown local agent harness '{}'", harness_name))?;
    check_available(harness.command, stopped).map_err(|why| {
        let name = harness.name;
        format!("local agent harness '{name}' is not available ({why})")
    })?;
    call_local_harness(harness, config, packet, stopped)
}

fn call_local_harness(
    harness: LocalHarness,
    config: &Value,
    packet: &Value,
    stopped: &Stopped,
) -> Result<BackendResult, String> {
    let args = (harness.build_args)(packet, config);
    Ok(BackendResult {
        text: run_command(harness.command, &args, None, stopped)?,
        backend: harness.name.to_string(),
        model: None,
    })
}

fn local_harnesses() -> &'static [LocalHarness] {
    &[
        LocalHarness {
            name: "claude",
            command: "claude",
            build_args: claude_args,
        },
        LocalHarness {
            name: "codex",
            command: "codex",
            build_args: codex_args,
        },
    ]
}

fn claude_args(packet: &Value, config: &Value) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        format_prompt_packet(packet),
        "--output-format".to_string(),
        "text".to_string(),
        "--no-session-persistence".to_string(),
        "--tools".to_string(),
        "".to_string(),
    ];
    if let Some(system) = packet.get("system").and_then(Value::as_str) {
        if !system.is_empty() {
            args.push("--system-prompt".to_string());
            args.push(system.to_string());
        }
    }
    if let Some(model) = config.get("model").and_then(Value::as_str) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    args
}

fn codex_args(packet: &Value, _config: &Value) -> Vec<String> {
    vec![
        "exec".to_string(),
        "--skip-git-repo-check".to_string(),
        packet.to_string(),
    ]
}

fn call_provider_api(
    backend: &str,
    config: &Value,
    packet: &Value,
    stopped: &Stopped,
) -> Result<BackendResult, String> {
    let provider = if backend == "provider_api" {
        config
            .get("provider")
            .and_then(Value::as_str)
            .ok_or_else(|| "provider_api backend requires config.provider".to_string())?
    } else {
        backend
    };
    match provider {
        "openai" => call_openai(config, packet, stopped),
        "anthropic" => call_anthropic(config, packet, stopped),
        other => Err(format!("unknown provider_api provider '{}'", other)),
    }
}

fn call_openai(config: &Value, packet: &Value, stopped: &Stopped) -> Result<BackendResult, String> {
    let key =
        std::env::var("OPENAI_API_KEY").map_err(|_| "OPENAI_API_KEY is not set".to_string())?;
    let body = openai_request(config, packet);
    let response = post_json(
        "OpenAI",
        "https://api.openai.com/v1/responses",
        &[("authorization", &format!("Bearer {}", key))],
        &body,
        stopped,
    )?;
    Ok(BackendResult {
        text: openai_answer(&response).ok_or("OpenAI response did not include output text")?,
        backend: "openai".to_string(),
        model: string_config(&body, "model"),
    })
}

fn openai_request(config: &Value, packet: &Value) -> Value {
    json!({
        "model": config.get("model").and_then(Value::as_str).unwrap_or("gpt-5.4-mini"),
        "input": format_prompt_packet(packet),
    })
}

/// The answer's text: `output_text` when it is there, or every text part of
/// its `output`, joined.
fn openai_answer(response: &Value) -> Option<String> {
    if let Some(text) = response.get("output_text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    let mut parts = Vec::new();
    for output in response.get("output")?.as_array()? {
        // A reasoning item has no content.
        let content = output.get("content").and_then(Value::as_array);
        for part in content.into_iter().flatten() {
            parts.extend(part.get("text").and_then(Value::as_str));
        }
    }
    (!parts.is_empty()).then(|| parts.concat())
}

fn call_anthropic(
    config: &Value,
    packet: &Value,
    stopped: &Stopped,
) -> Result<BackendResult, String> {
    let key = std::env::var("ANTHROPIC_API_KEY")
        .map_err(|_| "ANTHROPIC_API_KEY is not set".to_string())?;
    let body = anthropic_request(config, packet);
    let response = post_json(
        "Anthropic",
        "https://api.anthropic.com/v1/messages",
        &[("x-api-key", &key), ("anthropic-version", "2023-06-01")],
        &body,
        stopped,
    )?;
    Ok(BackendResult {
        text: anthropic_answer(&response)
            .ok_or("Anthropic response did not include text content")?,
        backend: "anthropic".to_string(),
        model: string_config(&body, "model"),
    })
}

fn anthropic_request(config: &Value, packet: &Value) -> Value {
    json!({
        "model": config.get("model").and_then(Value::as_str).unwrap_or("claude-sonnet-4-5"),
        "max_tokens": config.get("max_tokens").and_then(whole).unwrap_or(1024),
        "system": packet.get("system").and_then(Value::as_str).unwrap_or(""),
        "messages": [{ "role": "user", "content": format_prompt_packet(packet) }],
    })
}

/// The answer's first text block.
fn anthropic_answer(response: &Value) -> Option<String> {
    let content = response.get("content")?.as_array()?;
    let text = content.iter().find_map(|item| item.get("text")?.as_str());
    text.map(str::to_string)
}

/// Posts `body` to `provider`'s `url`, and reads its answer as JSON.
fn post_json(
    provider: &'static str,
    url: &str,
    headers: &[(&'static str, &str)],
    body: &Value,
    stopped: &Stopped,
) -> Result<Value, String> {
    let (url, body) = (url.to_string(), body.to_string());
    let headers = [headers, &[("content-type", "application/json")]].concat();
    let headers: Vec<_> = (headers.into_iter())
        .map(|(name, value)| (name, value.to_string()))
        .collect();
    let answer = stopped.or_result(move || {
        let headers: Vec<_> = (headers.iter())
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let mut response = crate::http::post(&url, &headers, &body)
            .map_err(|err| format!("{provider} request failed: {err}"))?;
        crate::http::read_text(response.body_mut())
            .map_err(|err| format!("{provider} response was not text: {err}"))
    });
    let text = answer.ok_or_else(|| format!("{provider} request was stopped"))??;
    serde_json::from_str(&text).map_err(|err| format!("{provider} response was not JSON: {err}"))
}

fn format_prompt_packet(packet: &Value) -> String {
    let mut prompt = String::new();
    if let Some(task) = packet.get("task").and_then(Value::as_str) {
        prompt.push_str(task);
        prompt.push_str("\n\n");
    }
    prompt.push_str("Context packet:\n");
    prompt.push_str(&packet.to_string());
    prompt
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::test_support::WAIT_TIMEOUT;

    fn packet() -> Value {
        json!({ "system": "s", "task": "t" })
    }

    fn model_arg(config: Value) -> Option<String> {
        let args = claude_args(&packet(), &config);
        let at = args.iter().position(|arg| arg == "--model")?;
        Some(args[at + 1].clone())
    }

    #[test]
    fn claude_is_passed_the_configs_model_only_when_it_names_one() {
        assert_eq!(model_arg(json!({ "model": "x" })).as_deref(), Some("x"));
        assert_eq!(model_arg(json!({})), None);
        assert_eq!(model_arg(json!({ "model": null })), None);
    }

    #[test]
    fn providers_are_asked_for_the_configs_model_or_their_default() {
        let input = "t\n\nContext packet:\n{\"system\":\"s\",\"task\":\"t\"}";
        assert_eq!(
            openai_request(&json!({ "model": "x" }), &packet()),
            json!({ "model": "x", "input": input })
        );
        let config = json!({ "model": "x", "max_tokens": 64.0 });
        assert_eq!(
            anthropic_request(&config, &packet()),
            json!({
                "model": "x",
                "max_tokens": 64,
                "system": "s",
                "messages": [{ "role": "user", "content": input }],
            })
        );
        for request in [openai_request, anthropic_request] {
            assert!(request(&json!({}), &packet())["model"].is_string());
        }
    }

    #[test]
    fn an_openai_answer_is_its_output_text_or_every_text_part() {
        let summed = json!({ "output_text": "hello" });
        assert_eq!(openai_answer(&summed).as_deref(), Some("hello"));
        let parts = json!({ "output": [
            { "type": "reasoning", "summary": [] },
            { "type": "message", "content": [
                { "type": "output_text", "text": "hel" },
                { "type": "refusal", "refusal": "no" },
                { "type": "output_text", "text": "lo" },
            ] },
        ] });
        assert_eq!(openai_answer(&parts).as_deref(), Some("hello"));
        for empty in [json!({}), json!({ "output": [] }), json!("text")] {
            assert_eq!(openai_answer(&empty), None, "{empty}");
        }
    }

    #[test]
    fn an_anthropic_answer_is_its_first_text_block() {
        let answer = json!({ "content": [
            { "type": "thinking", "thinking": "hm" },
            { "type": "text", "text": "hello" },
        ] });
        assert_eq!(anthropic_answer(&answer).as_deref(), Some("hello"));
        for empty in [json!({}), json!({ "content": [] })] {
            assert_eq!(anthropic_answer(&empty), None, "{empty}");
        }
    }

    #[test]
    fn a_local_commands_args_must_be_an_array_of_text() {
        for args in [json!("-n"), json!(["-n", 1]), json!({})] {
            let config = json!({ "command": "fugue-no-such-command", "args": args });
            assert_eq!(
                call_backend("local_command", &config, &packet(), &Stopped::default()).unwrap_err(),
                "local_command backend expects config.args to be an array of text"
            );
        }
    }

    #[test]
    fn a_stopped_agent_starts_no_program() {
        let stopped = Stopped::default();
        stopped.set();
        let config = json!({ "command": "fugue-no-such-command" });
        for backend in ["local_command", "local:auto", "local:claude"] {
            let refusal = call_backend(backend, &config, &packet(), &stopped).unwrap_err();
            assert_eq!(refusal, "the agent was stopped", "{backend}");
        }
    }

    #[test]
    fn a_provider_that_never_replies_holds_up_no_stop() {
        let service = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", service.local_addr().unwrap());
        let stopped = Stopped::default();
        let stop = stopped.clone();
        let (answering, answer) = mpsc::channel();
        thread::spawn(move || answering.send(post_json("Test", &url, &[], &json!({}), &stopped)));
        let _asked = service.accept().unwrap();
        stop.set();
        assert_eq!(
            answer.recv_timeout(WAIT_TIMEOUT),
            Ok(Err("Test request was stopped".to_string()))
        );
    }
}
