//! Blocking HTTP helpers shared by the native (non-wasm) fetch paths.
//!
//! - 4xx and 5xx responses fail with `"<url>: status code <code> <reason>"`,
//!   as soon as the headers arrive.
//! - URLs may hold spaces, non-ASCII characters and internationalized
//!   hostnames.
//! - GET follows up to 5 redirects. POST follows none; the provider APIs that
//!   use it never redirect.
//! - A server that stalls cannot hang the caller: connecting, waiting for the
//!   response headers and the whole call, body and redirects included, each
//!   have a limit.
//! - Every request goes through one process-wide `Agent`, so repeat calls to
//!   a host reuse its pooled connection instead of a fresh TLS handshake.

use std::io::Read;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ureq::http::{header::LOCATION, Response, StatusCode};
use ureq::{Agent, Body};
use url::Url;

/// Cap on the decoded bytes [`read_text`] buffers.
pub(crate) const MAX_TEXT_BODY_BYTES: u64 = 10 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest wait for the response headers once the request is sent. Sized
/// for a non-streaming LLM reply, the slowest legitimate caller; the
/// Anthropic and OpenAI SDKs default to the same 10 minutes.
const RECV_RESPONSE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Longest a whole call may take, body included, so a download that stalls
/// part-way fails instead of blocking forever. Sized for a large sample
/// pack on a slow link.
const GLOBAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

const MAX_REDIRECTS: usize = 5;

/// The process-wide agent; its connection pool is shared by every caller.
fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| build_agent(RECV_RESPONSE_TIMEOUT, GLOBAL_TIMEOUT))
}

fn build_agent(recv_response: Duration, global: Duration) -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(recv_response))
        .timeout_global(Some(global))
        .build()
        .into()
}

/// Parses `url`, encoding what `ureq` refuses as written (spaces, non-ASCII,
/// international hostnames), and drops any fragment, which is never sent.
fn parse(url: &str) -> Result<Url, String> {
    let mut parsed = Url::parse(url).map_err(|err| format!("{url}: bad URL: {err}"))?;
    parsed.set_fragment(None);
    Ok(parsed)
}

fn is_followed_redirect(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Issues a GET request, following redirects; 4xx/5xx responses become `Err`.
pub(crate) fn get(url: &str) -> Result<Response<Body>, String> {
    get_with(agent(), url)
}

fn get_with(agent: &Agent, url: &str) -> Result<Response<Body>, String> {
    let mut target = parse(url)?;
    // Redirects are followed here because ureq drops the last path segment
    // for a query-only `Location` such as `?download=1`. Each hop is its own
    // `call`, which restarts ureq's global timer, so one deadline across the
    // hops keeps the whole GET, final body included, within its budget.
    let deadline = agent
        .config()
        .timeouts()
        .global
        .map(|budget| Instant::now() + budget);
    for _ in 0..=MAX_REDIRECTS {
        let remaining = deadline.map(|at| at.saturating_duration_since(Instant::now()));
        if remaining == Some(Duration::ZERO) {
            return Err(format!("{url}: timeout: global"));
        }
        let response = agent
            .get(target.as_str())
            .config()
            .timeout_global(remaining)
            .build()
            .call()
            .map_err(|err| format!("{url}: {err}"))?;
        if !is_followed_redirect(response.status()) {
            return check_status(url, response);
        }
        let Some(location) = response
            .headers()
            .get(LOCATION)
            // Some servers send UTF-8, which `to_str` rejects.
            .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
        else {
            return check_status(url, response);
        };
        target = target
            .join(location)
            .map_err(|err| format!("{url}: bad redirect to {location}: {err}"))?;
        target.set_fragment(None);
    }
    Err(format!("{url}: too many redirects"))
}

/// Issues a POST request with `body` as the payload; 4xx/5xx responses become `Err`.
pub(crate) fn post(
    url: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<Response<Body>, String> {
    let mut request = agent().post(parse(url)?.as_str());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send(body).map_err(|err| format!("{url}: {err}"))?;
    check_status(url, response)
}

/// Reads the whole body as text. Fails when the decoded body is larger than
/// [`MAX_TEXT_BODY_BYTES`]; invalid UTF-8 is replaced rather than rejected.
///
/// The cap is applied to the decoded reader: `BodyWithConfig::limit`
/// counts bytes before gzip decoding, so a small compressed body could still
/// expand without bound.
pub(crate) fn read_text(body: &mut Body) -> Result<String, String> {
    let mut bytes = Vec::new();
    body.as_reader()
        .take(MAX_TEXT_BODY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > MAX_TEXT_BODY_BYTES {
        return Err(format!("response body exceeds {MAX_TEXT_BODY_BYTES} bytes"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn check_status(url: &str, response: Response<Body>) -> Result<Response<Body>, String> {
    let status = response.status();
    if !status.is_client_error() && !status.is_server_error() {
        return Ok(response);
    }
    let mut message = format!("{url}: status code {}", status.as_u16());
    if let Some(reason) = status.canonical_reason() {
        message.push(' ');
        message.push_str(reason);
    }
    Err(message)
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
