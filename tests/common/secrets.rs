//! What a test does with a session's secrets, over the service and over HTTP.

use serde_json::Value;
use withnav::secrets::{SecretScope, SecretSubmission, SecretTtl, SecretView};
use withnav::session::{Service, SessionId};

use super::sse::{SseFrame, read_sse};

/// Stores `name`=`value` for `session`'s conversation tree, with the chosen
/// scope and ttl, through the same entry point the Captain's "Provide anyway"
/// uses (no request waits).
pub async fn store_secret(
    service: &Service,
    session: SessionId,
    name: &str,
    value: &str,
    scope: SecretScope,
    ttl: SecretTtl,
) -> SecretView {
    service
        .submit_secret(
            session,
            &format!("late-{}", ulid::Ulid::generate()),
            SecretSubmission {
                name: Some(name.to_string()),
                value: Some(value.to_string()),
                ttl,
                scope,
                decline: false,
            },
        )
        .await
        .expect("store secret")
        .secret
        .expect("stored view")
}

pub async fn post_secret(base: &str, id: &str, request: &str, body: &Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{base}/v1/sessions/{id}/secrets/{request}"))
        .json(body)
        .send()
        .await
        .expect("post secret")
}

pub fn turn_ends(frames: &[SseFrame]) -> usize {
    frames
        .iter()
        .filter(|f| f.kind().as_deref() == Some("turn.end"))
        .count()
}

/// Reads the whole stream from the start until `turn.end` number `turns` arrived; panics
/// when the stream stops first, so a missing turn never passes as an empty one.
pub async fn frames_until_turns(base: &str, id: &str, turns: usize) -> Vec<SseFrame> {
    let read = read_sse(base, id, None, |frames| turn_ends(frames) >= turns).await;
    assert!(
        turn_ends(&read.frames) >= turns,
        "expected {turns} turn.end, the stream stopped ({:?}) after {}",
        read.end,
        turn_ends(&read.frames)
    );
    read.frames
}
