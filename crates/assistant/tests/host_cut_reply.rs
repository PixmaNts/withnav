//! A reply the service's own end cuts: what the owner was reading is still there after the next
//! start, the turn says it was interrupted, and the conversation takes the next message. The real
//! program is stopped and killed; the model is a scripted local provider.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Method, Response};
use serde_json::{Value, json};

#[path = "support/serve.rs"]
mod serve;
use serve::{Server, serve};

/// A provider that streams `pieces`, then holds the reply open without ending it.
struct Holding {
    base: String,
}

fn piece(text: &str) -> String {
    let chunk = json!({"choices": [{"index": 0, "delta": {"content": text}}]});
    format!("data: {chunk}\n\n")
}

impl Holding {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        // The connections are kept so that the reply stays open until the test ends.
        let held = Arc::new(Mutex::new(Vec::new()));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{}{}",
                    piece("Il était "),
                    piece("une fois")
                );
                let _ = stream.flush();
                held.lock().unwrap().push(stream);
            }
        });
        Self { base }
    }
}

fn configure(home: &Path, base: &str) {
    let config = home.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let models = json!({
        "providers": {"local": {"base_url": base}},
        "models": {"local/chat": {"provider": "local", "model": "chat", "api": "chat",
                                   "supports_tools": true, "context_window": 128000}}
    });
    std::fs::write(config.join("models.json"), models.to_string()).unwrap();
    let roles =
        json!({"default_agent": "assistant", "agents": {"assistant": {"model": "local/chat"}}});
    std::fs::write(config.join("config.json"), roles.to_string()).unwrap();
}

const ROUTE: &str = "/api/v1/personas/coordinator/conversations";

/// The open event stream of the conversation at `route`: a reply's pieces are never replayed, so
/// it is opened before the message that starts the reply.
async fn listen(server: &Server, cookie: &str, route: &str) -> Response {
    listen_after(server, cookie, route, None).await
}

/// [`listen`], as a page does that reconnects: from the last event it applied.
async fn listen_after(
    server: &Server,
    cookie: &str,
    route: &str,
    applied: Option<&Value>,
) -> Response {
    let path = format!("{route}/events");
    let applied = applied.map(|event| event["seq"].to_string());
    let mut headers = vec![("cookie", cookie)];
    if let Some(applied) = &applied {
        headers.push(("last-event-id", applied.as_str()));
    }
    let response = server.send(Method::GET, &path, &headers, None).await;
    assert_eq!(response.status(), 200);
    response
}

/// The events of `response`, read until `enough` or the end of the stream.
async fn events(mut response: Response, enough: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let (mut text, mut events) = (String::new(), Vec::new());
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(20), response.chunk())
        .await
        .unwrap_or_else(|_| panic!("no event within 20 s after {events:?}"))
        .unwrap()
    {
        text.push_str(std::str::from_utf8(&chunk).unwrap());
        while let Some(end) = text.find("\n\n") {
            let frame: String = text.drain(..end + 2).collect();
            if let Some(data) = frame.lines().find_map(|line| line.strip_prefix("data:"))
                && let Ok(event) = serde_json::from_str::<Value>(data)
            {
                events.push(event);
            }
        }
        if enough(&events) || Instant::now() > deadline {
            break;
        }
    }
    events
}

async fn post(server: &Server, cookie: &str, route: &str, body: Value) -> Value {
    let headers = [
        ("cookie", cookie),
        ("origin", server.base.as_str()),
        ("x-assistant-request", "1"),
    ];
    let response = server
        .send(Method::POST, route, &headers, Some(&body))
        .await;
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(status.is_success(), "{status}: {body}");
    serde_json::from_str(&body).unwrap()
}

/// Has the Coordinator start a reply that never ends, sends the service `signal` once the owner
/// read its first words, starts it again, and checks what the owner finds.
async fn cut(signal: &str) {
    let provider = Holding::start();
    let (_dir, home) = serve::home();
    configure(&home, &provider.base);
    let mut server = serve(&home, &[]);
    let cookie = server.pair(&server.base).await;
    let created = post(&server, &cookie, ROUTE, json!({})).await;
    let route = format!("{ROUTE}/{}", created["session_id"].as_str().unwrap());
    let message = json!({"content": [{"type": "text", "text": "Raconte"}]});
    let say = format!("{route}/messages");
    let stream = listen(&server, &cookie, &route).await;
    post(&server, &cookie, &say, message.clone()).await;
    let read = events(stream, |events| {
        events.iter().filter(|e| e["kind"] == "llm.delta").count() == 2
    })
    .await;
    assert_eq!(
        read.iter().filter(|e| e["kind"] == "llm.delta").count(),
        2,
        "{read:?}"
    );
    // The text is kept at most 0.2 s behind what the owner reads.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let sent = Command::new("kill")
        .args([signal, &server.child.id().to_string()])
        .status();
    assert!(sent.unwrap().success());
    server.child.wait().unwrap();

    let server = serve(&home, &[]);
    let after = events(listen(&server, &cookie, &route).await, |_| false).await;
    let kinds: Vec<&str> = after.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds.iter().filter(|kind| **kind == "llm.response").count(),
        1,
        "{kinds:?}"
    );
    let of = |kind: &str| after.iter().rfind(|e| e["kind"] == kind).unwrap();
    assert_eq!(
        of("llm.response")["payload"]["message"]["text"],
        "Il était une fois"
    );
    assert_eq!(of("turn.end")["payload"]["outcome"], "interrupted");
    assert_eq!(kinds.last(), Some(&"session.end"), "{kinds:?}");
    let turns = kinds.iter().filter(|kind| kind.starts_with("turn."));
    assert_eq!(turns.collect::<Vec<_>>(), [&"turn.start", &"turn.end"]);

    // A page that stayed open reconnects after each event it had applied, pieces included: it gets
    // everything the store holds after that one, and at least the end of the turn.
    let recovered: Vec<&Value> = after
        .iter()
        .filter(|e| e["seq"].as_u64() > read.last().unwrap()["seq"].as_u64())
        .collect();
    assert_eq!(recovered.last().unwrap()["kind"], "session.end");
    for applied in &read {
        let stream = listen_after(&server, &cookie, &route, Some(applied)).await;
        let missed = events(stream, |_| false).await;
        let expected: Vec<&Value> = after
            .iter()
            .filter(|e| e["seq"].as_u64() > applied["seq"].as_u64())
            .collect();
        assert_eq!(missed.iter().collect::<Vec<_>>(), expected, "{applied}");
        for kind in ["llm.response", "turn.end", "session.end"] {
            assert!(
                missed.iter().any(|e| e["kind"] == kind),
                "{applied}: {missed:?}"
            );
        }
    }

    // The conversation goes on from there, and nothing of the past is closed twice.
    post(
        &server,
        &cookie,
        ROUTE,
        json!({"resume": created["session_id"]}),
    )
    .await;
    let stream = listen(&server, &cookie, &route).await;
    post(&server, &cookie, &say, message).await;
    let again = events(stream, |events| {
        events.iter().any(|e| e["kind"] == "llm.delta")
    })
    .await;
    assert!(again.iter().any(|e| e["kind"] == "llm.delta"), "{again:?}");
}

// Given a reply the owner is reading
// When the service stops, as systemd stops it, and starts again
// Then the text received is in the conversation, its turn ended as interrupted, and the next
//   message gets a reply
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_cut_by_a_stop_keeps_what_was_received() {
    cut("-TERM").await;
}

// Given a reply the owner is reading
// When the service is killed and starts again
// Then it is the same: nothing of the reply was stored by the dying process itself
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_cut_by_a_kill_keeps_what_was_received() {
    cut("-KILL").await;
}
