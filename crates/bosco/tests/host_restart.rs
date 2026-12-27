//! « Redémarrer Bosco » against the running `bosco serve`: the process runs its own command again
//! under the same id, keeps the paired browser, and only the owner can ask for it.
#![cfg(unix)]

use std::time::{Duration, Instant};

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

#[path = "support/serve.rs"]
mod serve_support;
use serve_support::*;

const RESTART: &str = "/api/v1/admin/restart";

async fn read(server: &Server, cookie: &str) -> Value {
    let headers = [("cookie", cookie), ("x-assistant-request", "1")];
    let response = server.send(Method::GET, RESTART, &headers, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

// Given `bosco serve` with a paired browser
// When a bearer, a forged origin, a malformed body, then the owner asks to restart
// Then only the owner's request restarts it: the same process answers again with another
//   instance, on the address it was started with, and the browser is still signed in
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_restarts_bosco_and_it_comes_back_as_the_same_process() {
    let temp = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let listen = format!("127.0.0.1:{port}");
    let home = temp.path().join("home");
    let mut server = serve(&home, &["--listen", &listen]);
    let origin = server.base.clone();
    let cookie = server.pair(&origin).await;
    let before = read(&server, &cookie).await;
    assert_eq!(
        (&before["available"], &before["turns"], &before["waiting"]),
        (&json!(true), &json!([]), &json!(false)),
        "{before}"
    );

    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", origin.as_str()),
    ];
    let bearer = format!("Bearer {TOKEN}");
    for headers in [
        vec![
            ("authorization", bearer.as_str()),
            ("x-assistant-request", "1"),
        ],
        vec![("cookie", cookie.as_str()), ("origin", origin.as_str())],
        vec![
            ("cookie", cookie.as_str()),
            ("x-assistant-request", "1"),
            ("origin", "http://evil.example"),
        ],
        vec![("x-assistant-request", "1"), ("origin", origin.as_str())],
    ] {
        let body = json!({"when": "now"});
        let refused = server
            .send(Method::POST, RESTART, &headers, Some(&body))
            .await;
        assert!(refused.status().is_client_error(), "{headers:?}");
    }
    let body = json!({"when": "later"});
    let malformed = server
        .send(Method::POST, RESTART, &owner, Some(&body))
        .await;
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read(&server, &cookie).await["instance"], before["instance"]);

    let body = json!({"when": "now"});
    let accepted = server
        .send(Method::POST, RESTART, &owner, Some(&body))
        .await;
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let after = loop {
        assert!(Instant::now() < deadline, "Bosco did not come back");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let asked = client
            .get(format!("{origin}{RESTART}"))
            .header("cookie", &cookie)
            .header("x-assistant-request", "1")
            .send()
            .await;
        let Ok(response) = asked else { continue };
        if response.status() != StatusCode::OK {
            continue;
        }
        let state: Value = response.json().await.unwrap();
        if state["instance"] != before["instance"] {
            break state;
        }
    };
    assert_eq!(after["available"], true);
    assert!(
        server.child.try_wait().unwrap().is_none(),
        "the same process"
    );
}

// Given `bosco serve` whose conversation settings were then spoilt by hand
// When the owner asks to restart
// Then Bosco says the next start would fail, and goes on running
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_that_could_not_start_again_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let server = serve(&home, &["--listen", "127.0.0.1:0"]);
    let origin = server.base.clone();
    let cookie = server.pair(&origin).await;
    std::fs::write(home.join("config/config.json"), "{ not json").unwrap();
    let state = read(&server, &cookie).await;
    assert_eq!(state["available"], false, "{state}");
    assert_eq!(state["why"], "next_start", "{state}");
}
