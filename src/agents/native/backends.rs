//! The programs and services that answer an agent's requests.

use std::io::{ErrorKind, Write};
use std::process::{Command, Stdio};
use std::thread;

use serde_json::{json, Value};

use super::controls::{string_config, whole};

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
pub(super) fn call_backend(
    backend: &str,
    config: &Value,
    packet: &Value,
) -> Result<BackendResult, String> {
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

    match backend {
        "local_command" => call_local_command(config, packet),
        backend if backend.starts_with("local:") => {
            call_local_harness_backend(backend, config, packet)
        }
        "openai" | "anthropic" | "provider_api" => call_provider_api(backend, config, packet),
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

fn call_local_command(config: &Value, packet: &Value) -> Result<BackendResult, String> {
    let command = config
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| "local_command backend requires config.command".to_string())?;
    let args: Vec<String> = config
        .get("args")
        .and_then(Value::as_array)
        .map(|args| {
            args.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    run_command(command, &args, Some(&packet.to_string()), "local_command")
}

fn call_local_harness_backend(
    backend: &str,
    config: &Value,
    packet: &Value,
) -> Result<BackendResult, String> {
    let harness_name = backend.trim_start_matches("local:");
    if harness_name == "auto" {
        for harness in local_harnesses().iter().copied() {
            if command_available(harness.command) {
                eprintln!("[agent] auto-selected harness '{}'", harness.name);
                return call_local_harness(harness, config, packet);
            }
            eprintln!(
                "[agent] harness '{}' unavailable (command '{}' not found)",
                harness.name, harness.command
            );
        }
        let tried = local_harnesses()
            .iter()
            .map(|harness| harness.name)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "no supported local agent command found (tried {})",
            tried
        ));
    }

    let harness = local_harnesses()
        .iter()
        .copied()
        .find(|harness| harness.name == harness_name)
        .ok_or_else(|| format!("unknown local agent harness '{}'", harness_name))?;
    if !command_available(harness.command) {
        return Err(format!(
            "local agent harness '{}' is not available (missing command '{}')",
            harness.name, harness.command
        ));
    }
    call_local_harness(harness, config, packet)
}

fn call_local_harness(
    harness: LocalHarness,
    config: &Value,
    packet: &Value,
) -> Result<BackendResult, String> {
    let args = (harness.build_args)(packet, config);
    run_command(harness.command, &args, None, harness.name)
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
        "openai" => call_openai(config, packet),
        "anthropic" => call_anthropic(config, packet),
        other => Err(format!("unknown provider_api provider '{}'", other)),
    }
}

fn call_openai(config: &Value, packet: &Value) -> Result<BackendResult, String> {
    let key =
        std::env::var("OPENAI_API_KEY").map_err(|_| "OPENAI_API_KEY is not set".to_string())?;
    let model = config
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gpt-5.4-mini");
    let input = format_prompt_packet(packet);
    let body = json!({
        "model": model,
        "input": input,
    });
    let response = post_json(
        "OpenAI",
        "https://api.openai.com/v1/responses",
        &[("authorization", &format!("Bearer {}", key))],
        &body,
    )?;
    let text = response
        .get("output_text")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| extract_openai_output_text(&response))
        .ok_or_else(|| "OpenAI response did not include output text".to_string())?;
    Ok(BackendResult {
        text,
        backend: "openai".to_string(),
        model: Some(model.to_string()),
    })
}

fn call_anthropic(config: &Value, packet: &Value) -> Result<BackendResult, String> {
    let key = std::env::var("ANTHROPIC_API_KEY")
        .map_err(|_| "ANTHROPIC_API_KEY is not set".to_string())?;
    let model = config
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("claude-sonnet-4-5");
    let max_tokens = config.get("max_tokens").and_then(whole).unwrap_or(1024);
    let body = json!({
        "model": model,
        "max_tokens": max_tokens,
        "system": packet.get("system").and_then(Value::as_str).unwrap_or(""),
        "messages": [
            {
                "role": "user",
                "content": format_prompt_packet(packet)
            }
        ]
    });
    let response = post_json(
        "Anthropic",
        "https://api.anthropic.com/v1/messages",
        &[("x-api-key", &key), ("anthropic-version", "2023-06-01")],
        &body,
    )?;
    let text = response
        .get("content")
        .and_then(Value::as_array)
        .and_then(|content| content.iter().find_map(|item| item.get("text")?.as_str()))
        .ok_or_else(|| "Anthropic response did not include text content".to_string())?
        .to_string();
    Ok(BackendResult {
        text,
        backend: "anthropic".to_string(),
        model: Some(model.to_string()),
    })
}

/// Posts `body` to `provider`'s `url`, and reads its answer as JSON.
fn post_json(
    provider: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> Result<Value, String> {
    let headers = [headers, &[("content-type", "application/json")]].concat();
    let mut response = crate::http::post(url, &headers, &body.to_string())
        .map_err(|err| format!("{provider} request failed: {err}"))?;
    let text = crate::http::read_text(response.body_mut())
        .map_err(|err| format!("{provider} response was not text: {err}"))?;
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

fn extract_openai_output_text(response: &Value) -> Option<String> {
    let mut parts = Vec::new();
    for output in response.get("output")?.as_array()? {
        for content in output.get("content")?.as_array()? {
            if let Some(text) = content.get("text").and_then(Value::as_str) {
                parts.push(text.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(""))
    }
}

/// Runs `command` to its end, writing it `stdin_payload`; its answer is what
/// it prints.
fn run_command(
    command: &str,
    args: &[String],
    stdin_payload: Option<&str>,
    backend: &str,
) -> Result<BackendResult, String> {
    let mut child = Command::new(command)
        .args(args)
        .stdin(if stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to spawn '{}': {}", command, err))?;

    // Written beside the wait, which drains the output: a command that
    // answers as it reads would otherwise fill its pipe and stop reading.
    let stdin = child.stdin.take().zip(stdin_payload);
    let (written, output) = thread::scope(|scope| {
        let writer = scope.spawn(|| match stdin {
            Some((mut stdin, payload)) => stdin.write_all(payload.as_bytes()),
            None => Ok(()),
        });
        let output = child.wait_with_output();
        (writer.join().expect("the writer does not panic"), output)
    });
    let output = output.map_err(|err| format!("failed to wait for '{}': {}", command, err))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{} failed: {}", command, stderr.trim()));
    }
    // A command may answer without reading all it was sent.
    if let Err(err) = written.or_else(|err| match err.kind() {
        ErrorKind::BrokenPipe => Ok(()),
        _ => Err(err),
    }) {
        return Err(format!("failed to write to '{}': {}", command, err));
    }
    Ok(BackendResult {
        text: String::from_utf8_lossy(&output.stdout).trim().to_string(),
        backend: backend.to_string(),
        model: None,
    })
}

fn command_available(command: &str) -> bool {
    Command::new(command)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{call_backend, claude_args};

    fn model_arg(config: serde_json::Value) -> Option<String> {
        let args = claude_args(&json!({ "system": "s", "task": "t" }), &config);
        let at = args.iter().position(|arg| arg == "--model")?;
        Some(args[at + 1].clone())
    }

    #[test]
    fn claude_is_passed_the_configs_model_only_when_it_names_one() {
        assert_eq!(model_arg(json!({ "model": "x" })).as_deref(), Some("x"));
        assert_eq!(model_arg(json!({})), None);
        assert_eq!(model_arg(json!({ "model": null })), None);
    }

    fn run_local(command: &str, args: serde_json::Value, task: &str) -> Result<String, String> {
        let config = json!({ "command": command, "args": args });
        call_backend("local_command", &config, &json!({ "task": task })).map(|result| result.text)
    }

    #[test]
    fn a_command_that_answers_while_it_reads_gets_the_whole_packet() {
        // Past what either pipe holds.
        let task = "x".repeat(1 << 20);
        let packet = json!({ "task": task }).to_string();
        assert!(run_local("cat", json!([]), &task).unwrap() == packet);
    }

    #[test]
    fn a_command_need_not_read_its_packet() {
        let task = "x".repeat(1 << 20);
        let answer = run_local("sh", json!(["-c", "echo done"]), &task);
        assert_eq!(answer.as_deref(), Ok("done"));
    }

    #[test]
    fn a_failing_command_is_refused_with_what_it_said() {
        let answer = run_local("sh", json!(["-c", "echo no model >&2; exit 3"]), "t");
        assert_eq!(answer.unwrap_err(), "sh failed: no model");
        let missing = run_local("fugue-no-such-command", json!([]), "t").unwrap_err();
        assert!(missing.contains("failed to spawn"), "{missing}");
    }
}
