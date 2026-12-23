use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::thread;

use super::*;

/// Answers one request with each of `replies` in turn on a loopback port.
/// Returns its base URL and the requests as they arrive.
fn serve(replies: Vec<Vec<u8>>) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (requests, received) = channel();
    thread::spawn(move || {
        for (reply, stream) in replies.iter().zip(listener.incoming()) {
            let mut stream = BufReader::new(stream.unwrap());
            let _ = requests.send(read_request(&mut stream));
            // The client may stop reading early.
            let _ = stream.get_mut().write_all(reply);
        }
    });
    (base, received)
}

/// One request: its head, then the body its `Content-Length` states.
fn read_request(stream: &mut impl BufRead) -> String {
    let mut request = String::new();
    while !request.ends_with("\r\n\r\n") {
        if stream.read_line(&mut request).unwrap() == 0 {
            return request;
        }
    }
    let head = request.to_ascii_lowercase();
    let length = (head.lines()).find_map(|line| line.strip_prefix("content-length: "));
    let mut body = vec![0; length.map_or(0, |length| length.parse().unwrap())];
    stream.read_exact(&mut body).unwrap();
    request + &String::from_utf8(body).unwrap()
}

fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    [head.as_bytes(), body].concat()
}

fn redirect(location: &str) -> Vec<u8> {
    reply("302 Found", &format!("Location: {location}\r\n"), b"")
}

/// The path a request asks for.
fn path(request: &str) -> &str {
    request.split(' ').nth(1).unwrap()
}

#[test]
fn get_returns_the_body() {
    let (base, _) = serve(vec![reply("200 OK", "", b"hello")]);
    let mut response = get(&base).unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(read_text(response.body_mut()).unwrap(), "hello");
}

#[test]
fn post_sends_its_headers_and_body() {
    let (base, requests) = serve(vec![reply("200 OK", "", b"answer")]);
    let mut response = post(&base, &[("x-api-key", "k")], "{\"a\":1}").unwrap();
    assert_eq!(read_text(response.body_mut()).unwrap(), "answer");
    let request = requests.recv().unwrap();
    assert!(request.starts_with("POST / "), "{request}");
    assert!(request.contains("x-api-key: k\r\n"), "{request}");
    assert!(request.ends_with("\r\n\r\n{\"a\":1}"), "{request}");
}

#[test]
fn an_http_error_names_the_url_and_status() {
    let (base, _) = serve(vec![
        reply("404 Not Found", "", b"no such sample"),
        reply("401 Unauthorized", "", b"{}"),
    ]);
    let error = get(&base).unwrap_err();
    assert_eq!(error, format!("{base}: status code 404 Not Found"));
    let error = post(&base, &[], "{}").unwrap_err();
    assert_eq!(error, format!("{base}: status code 401 Unauthorized"));
}

#[test]
fn read_text_replaces_invalid_utf8() {
    let (base, _) = serve(vec![reply("200 OK", "", b"ok\xff")]);
    let mut response = get(&base).unwrap();
    assert_eq!(read_text(response.body_mut()).unwrap(), "ok\u{fffd}");
}

#[test]
fn read_text_refuses_a_body_over_the_cap() {
    let body = vec![b'a'; MAX_TEXT_BODY_BYTES as usize + 1];
    let (base, _) = serve(vec![reply("200 OK", "", &body)]);
    let error = read_text(get(&base).unwrap().body_mut()).unwrap_err();
    assert!(error.contains("exceeds"), "{error}");
}

#[test]
fn urls_are_encoded_and_lose_their_fragment() {
    for (written, sent) in [
        (
            "https://host/kick drum%2B.wav?q=a b#frag",
            "https://host/kick%20drum%2B.wav?q=a%20b",
        ),
        (
            "https://b\u{fc}cher.de/caf\u{e9}.wav",
            "https://xn--bcher-kva.de/caf%C3%A9.wav",
        ),
    ] {
        assert_eq!(parse(written).unwrap().as_str(), sent);
    }
    let error = parse("not a url").unwrap_err();
    assert!(error.starts_with("not a url: bad URL"), "{error}");
}

#[test]
fn get_accepts_spaces_in_the_path() {
    let (base, requests) = serve(vec![reply("200 OK", "", b"")]);
    get(&format!("{base}/kick drum.wav")).unwrap();
    assert_eq!(path(&requests.recv().unwrap()), "/kick%20drum.wav");
}

#[test]
fn get_follows_a_redirect_from_the_path_it_asked_for() {
    for (location, followed) in [
        ("?download=1", "/samples/kick.wav?download=1"),
        ("/samples/caf\u{e9}.wav", "/samples/caf%C3%A9.wav"),
        ("../other/snare.wav", "/other/snare.wav"),
    ] {
        let (base, requests) = serve(vec![redirect(location), reply("200 OK", "", b"ok")]);
        let mut response = get(&format!("{base}/samples/kick.wav")).unwrap();
        assert_eq!(read_text(response.body_mut()).unwrap(), "ok");
        assert_eq!(path(&requests.recv().unwrap()), "/samples/kick.wav");
        assert_eq!(path(&requests.recv().unwrap()), followed);
    }
}

#[test]
fn get_follows_five_redirects_and_no_more() {
    let hops = |count| vec![redirect("/next"); count];
    let (base, _) = serve([hops(5), vec![reply("200 OK", "", b"")]].concat());
    assert!(get(&base).is_ok());
    let (base, _) = serve(hops(6));
    assert_eq!(
        get(&base).unwrap_err(),
        format!("{base}: too many redirects")
    );
}

#[test]
fn a_redirect_that_names_no_location_is_the_answer() {
    let (base, _) = serve(vec![reply("302 Found", "", b"here")]);
    let mut response = get(&base).unwrap();
    assert_eq!(response.status().as_u16(), 302);
    assert_eq!(read_text(response.body_mut()).unwrap(), "here");
}

#[test]
fn the_shared_agent_bounds_every_stall() {
    let timeouts = agent().config().timeouts();
    assert_eq!(timeouts.connect, Some(CONNECT_TIMEOUT));
    assert_eq!(timeouts.recv_response, Some(REPLY_TIMEOUT));
    assert_eq!(timeouts.global, Some(GLOBAL_TIMEOUT));
}

fn assert_timed_out(url: &str, error: &str) {
    assert!(error.starts_with(&format!("{url}: ")), "{error}");
    assert!(error.contains("timeout"), "{error}");
}

#[test]
fn a_server_that_never_answers_times_out() {
    // Its backlog accepts the connection, and nothing answers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/stalled.wav", listener.local_addr().unwrap());
    let agent = build_agent(Duration::from_millis(50), GLOBAL_TIMEOUT);
    assert_timed_out(&url, &get_with(&agent, &url).unwrap_err());
}

#[test]
fn redirect_hops_share_one_budget() {
    // Each hop fits the budget alone; together they overrun it. A slow
    // machine only lengthens them.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!("http://{address}/");
    let done = AtomicBool::new(false);
    let refusal = thread::scope(|scope| {
        scope.spawn(|| {
            for stream in listener.incoming().flatten() {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                let mut stream = BufReader::new(stream);
                read_request(&mut stream);
                thread::sleep(Duration::from_millis(150));
                let _ = stream.get_mut().write_all(&redirect("/next"));
            }
        });
        let agent = build_agent(REPLY_TIMEOUT, Duration::from_millis(500));
        let refusal = get_with(&agent, &url);
        done.store(true, Ordering::Relaxed);
        // Wakes the server from its wait for the next request.
        TcpStream::connect(address).unwrap();
        refusal
    });
    assert_timed_out(&url, &refusal.unwrap_err());
}

#[test]
fn a_refused_connection_names_the_url() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/gone", listener.local_addr().unwrap());
    drop(listener);
    let error = get(&url).unwrap_err();
    assert!(error.starts_with(&format!("{url}: ")), "{error}");
}
