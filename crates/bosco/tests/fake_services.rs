#[path = "fixtures/services/mod.rs"]
mod services;

use futures_util::FutureExt;
use services::{Exchange, Recorder};

async fn send(
    client: &reqwest::Client,
    recorder: &Recorder,
    token: &str,
    exchange: &Exchange,
) -> (u16, serde_json::Value) {
    let response = client
        .post(format!("{}{}", recorder.uri(), exchange.path))
        .bearer_auth(token)
        .json(&exchange.request)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap())
}

#[tokio::test]
async fn fake_services_record_requests_independently() {
    let fixtures = [
        services::telegram(),
        services::thunderbird(),
        services::model(),
        services::decision(),
    ];
    let tokens = [
        "telegram-fixture",
        "mail-fixture",
        "model-fixture",
        "decision-fixture",
    ];
    let mut servers = Vec::new();
    for (token, fixture) in tokens.iter().zip(&fixtures) {
        servers.push(Recorder::new(token, vec![fixture.clone()]).await);
    }
    let client = reqwest::Client::new();
    for ((server, token), fixture) in servers.iter().zip(tokens).zip(&fixtures) {
        assert_eq!(
            send(&client, server, token, fixture).await,
            (fixture.status, fixture.response.clone())
        );
    }
    for (server, fixture) in servers.iter().zip(&fixtures) {
        let tape = server.tape().await;
        assert_eq!(tape.len(), 1);
        assert_eq!(tape[0].request, fixture.request);
    }
}

#[tokio::test]
async fn authenticated_recorded_exchanges_replay_on_fresh_server() {
    let client = reqwest::Client::new();
    let first = services::model();
    let mut second = first.clone();
    second.request = serde_json::json!({"model":"other","messages":[]});
    second.status = 201;
    second.response = serde_json::json!({"response":"second"});
    let server = Recorder::new("model-fixture", vec![first.clone(), second.clone()]).await;
    for fixture in [&first, &second] {
        assert_eq!(
            send(&client, &server, "model-fixture", fixture).await,
            (fixture.status, fixture.response.clone())
        );
    }
    let tape = server.tape().await;
    assert_eq!(
        tape.iter().map(|item| &item.request).collect::<Vec<_>>(),
        vec![&first.request, &second.request]
    );
    let replay = server.fresh_replay(tape).await;
    for fixture in [&first, &second] {
        assert_eq!(
            send(&client, &replay, "model-fixture", fixture).await,
            (fixture.status, fixture.response.clone())
        );
    }
    for token in ["wrong-fixture", ""] {
        let status = client
            .post(format!("{}{}", replay.uri(), first.path))
            .bearer_auth(token)
            .json(&first.request)
            .send()
            .await
            .unwrap()
            .status();
        assert!(!status.is_success());
    }
    assert!(
        std::panic::AssertUnwindSafe(replay.tape())
            .catch_unwind()
            .await
            .is_err()
    );
}
