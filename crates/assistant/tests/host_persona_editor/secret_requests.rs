//! A persona's `request_secret`: the owner answers on the web interface, the value goes to the
//! vault and the model learns the name only.

use super::*;

const VALUE: &str = "zz9-asked-value-4c1e8a7b2d905f36";

fn request(name: &str) -> String {
    let args = json!({"name": name, "label": "Clé de la météo", "reason": "lire les prévisions"});
    format!("call request_secret {args}")
}

/// Says `text` to the Coordinator and returns the events of the turn, however it ends.
async fn said(host: &Host, id: &str, text: &str) -> Vec<Value> {
    let found = host.personas.roster().persona("coordinator").cloned();
    let service = host.personas.service(found.unwrap()).unwrap();
    let cursor = service.session_summary(id.parse().unwrap()).await;
    let cursor = cursor.unwrap().current_seq;
    let path = format!("/api/v1/personas/coordinator/conversations/{id}/messages");
    let body = json!({"content": [{"type": "text", "text": text}]});
    let sent = host.owner("POST", &path, &body).await;
    assert_eq!(sent.status(), StatusCode::OK);
    host.until_turn_end("coordinator", id, cursor).await
}

/// Answers `question`, and waits for the end of the turn that goes on when it is taken.
async fn reply(host: &Host, id: &str, question: &str, reply: Value) -> StatusCode {
    let found = host.personas.roster().persona("coordinator").cloned();
    let service = host.personas.service(found.unwrap()).unwrap();
    // A conversation not resumed yet after a restart has its events from the start.
    let summary = service.session_summary(id.parse().unwrap()).await;
    let cursor = summary.map_or(0, |s| s.current_seq);
    let path = format!("/api/v1/personas/coordinator/conversations/{id}/questions/{question}");
    let status = host.owner("POST", &path, &reply).await.status();
    if status == StatusCode::OK && cursor > 0 {
        host.until_turn_end("coordinator", id, cursor).await;
    }
    status
}

/// The question of the turn's secret request.
fn asked(events: &[Value]) -> String {
    let question = events
        .iter()
        .find(|event| event["kind"] == "agent.yield")
        .unwrap_or_else(|| panic!("no question: {events:?}"));
    assert_eq!(question["payload"]["kind"], "secret", "{question}");
    let id = question["payload"]["question_call_id"].as_str();
    id.unwrap().to_owned()
}

async fn requests(host: &Host) -> Vec<String> {
    let sent = host.provider.received_requests().await.unwrap();
    sent.iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect()
}

/// Waits until the model has read `text`.
async fn read_by_the_model(host: &Host, text: &str) -> String {
    for _ in 0..300 {
        if let Some(found) = requests(host).await.pop()
            && found.contains(text)
        {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the model never read {text:?}");
}

fn stored(host: &Host, name: &str) -> Option<String> {
    assistant::secrets::get(&host.dirs.config_dir, name).unwrap()
}

// Given the Coordinator, which may ask for a secret by default, waiting for one
// When Bosco restarts and the owner types the value on the page
// Then it is in the vault under the name in lower case, the model reads that name, and the value
//   is in no model request, log or file
#[tokio::test]
async fn a_secret_asked_for_goes_to_the_vault_and_the_model_learns_its_name_only() {
    let logs = log_capture::Capture::start();
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    let question = asked(&said(&host, &id, &request("WEATHER_KEY")).await);
    assert!(requests(&host).await[0].contains("request_secret"));
    let host = host.restart().await;
    let answer = json!({"kind": "secret", "value": VALUE});
    assert_eq!(
        reply(&host, &id, &question, answer.clone()).await,
        StatusCode::OK
    );
    let read = read_by_the_model(&host, "Stored in the vault as `weather_key`").await;
    assert!(read.contains("{secret:weather_key}"), "{read}");
    assert_eq!(stored(&host, "weather_key").as_deref(), Some(VALUE));
    let again = reply(&host, &id, &question, answer).await;
    assert_eq!(again, StatusCode::CONFLICT);
    assert!(!requests(&host).await.concat().contains(VALUE));
    assert!(!logs.text().contains(VALUE));
    assert_eq!(
        holding(host._root.path(), VALUE),
        Vec::<std::path::PathBuf>::new()
    );
}

// Given a conversation waiting for a secret
// When the owner ignores the request, then, on a second one, writes a message instead
// Then nothing is stored either time, and the model reads that it got no answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_request_is_ignored_and_a_message_is_never_taken_for_the_secret() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    let question = asked(&said(&host, &id, &request("WEATHER_KEY")).await);
    let ignore = json!({"kind": "ignore"});
    assert_eq!(reply(&host, &id, &question, ignore).await, StatusCode::OK);
    assert!(requests(&host).await.last().unwrap().contains("no answer"));

    let question = asked(&said(&host, &id, &request("WEATHER_KEY")).await);
    said(&host, &id, VALUE).await;
    let late = json!({"kind": "secret", "value": VALUE});
    assert_eq!(
        reply(&host, &id, &question, late).await,
        StatusCode::CONFLICT
    );
    assert_eq!(stored(&host, "weather_key"), None);
}

// Given names Bosco keeps for itself
// When a persona asks for one
// Then the owner is not asked, and the model reads why
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_bosco_keeps_for_itself_is_not_asked_for() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    for name in ["OIDC_CLIENT_SECRET", "TELEGRAM_BOT_TOKEN"] {
        let events = said(&host, &id, &request(name)).await;
        assert!(events.iter().all(|e| e["kind"] != "agent.yield"), "{name}");
        read_by_the_model(&host, "cannot be asked for").await;
    }
}
