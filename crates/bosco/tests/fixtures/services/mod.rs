//! Limited, deterministic HTTP stubs built on the gateway tests' wiremock.

use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, header, method, path},
};

#[derive(Clone)]
pub struct Exchange {
    pub path: String,
    pub request: Value,
    pub status: u16,
    pub response: Value,
}

pub struct Recorder {
    server: MockServer,
    token: String,
    fixtures: Vec<Exchange>,
}

impl Recorder {
    /// Each server has a distinct fixture credential and independent request log.
    pub async fn new(token: &str, fixtures: Vec<Exchange>) -> Self {
        let server = MockServer::start().await;
        for exchange in &fixtures {
            Mock::given(method("POST"))
                .and(path(exchange.path.clone()))
                .and(header("authorization", format!("Bearer {token}")))
                .and(body_json(exchange.request.clone()))
                .respond_with(
                    ResponseTemplate::new(exchange.status).set_body_json(exchange.response.clone()),
                )
                .mount(&server)
                .await;
        }
        Self {
            server,
            token: token.into(),
            fixtures,
        }
    }

    pub fn uri(&self) -> String {
        self.server.uri()
    }

    /// Build a fixture tape in observed request order. Rejected requests cannot
    /// be represented as successful exchanges.
    pub async fn tape(&self) -> Vec<Exchange> {
        self.server
            .received_requests()
            .await
            .expect("request recording enabled")
            .into_iter()
            .map(|request| {
                assert_eq!(
                    request.method.as_str(),
                    "POST",
                    "rejected method cannot become a tape entry"
                );
                let auth = request
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok());
                assert_eq!(
                    auth,
                    Some(format!("Bearer {}", self.token).as_str()),
                    "unauthorized request cannot become a successful tape entry"
                );
                let body: Value =
                    serde_json::from_slice(&request.body).expect("fixture JSON request");
                self.fixtures
                    .iter()
                    .find(|fixture| fixture.path == request.url.path() && fixture.request == body)
                    .expect("matched fixture")
                    .clone()
            })
            .collect()
    }

    pub async fn fresh_replay(&self, tape: Vec<Exchange>) -> Self {
        Self::new(&self.token, tape).await
    }
}

/// These are minimal sample wire shapes, not end-to-end client compatibility tests.
pub fn telegram() -> Exchange {
    Exchange {
        path: "/botfixture/sendMessage".into(),
        request: json!({"chat_id":1,"text":"fixture"}),
        status: 200,
        response: json!({"ok":true,"result":{"message_id":17}}),
    }
}
pub fn thunderbird() -> Exchange {
    Exchange {
        path: "/rpc".into(),
        request: json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"listAccounts","arguments":{}}}),
        status: 200,
        response: json!({"jsonrpc":"2.0","id":1,"result":{"content":[]}}),
    }
}
pub fn model() -> Exchange {
    Exchange {
        path: "/v1/chat/completions".into(),
        request: json!({"model":"fixture","messages":[]}),
        status: 200,
        response: json!({"choices":[{"index":0,"message":{"role":"assistant","content":"fixture answer"},"finish_reason":"stop"}]}),
    }
}
pub fn decision() -> Exchange {
    Exchange {
        path: "/systemone".into(),
        request: json!({"model":"fixture","state":"fixture","questions":[]}),
        status: 200,
        response: json!({"answers":[]}),
    }
}
