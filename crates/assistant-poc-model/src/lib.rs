//! PROTOTYPE model access for `assistant-poc`: one OpenAI-compatible chat-completions client, the
//! helpers that keep the API key out of requests, answers and state, the extraction of JSON from a
//! model answer, and the morning digest prompt ([`digest`]).
//!
//! The client never logs, stores or returns the key. Every answer that echoes it is refused, so a
//! confused or hostile endpoint cannot push the credential into the page or the saved state.

use std::{env, time::Duration};

use serde_json::{Value, json};

pub mod ask;
pub mod digest;

/// Environment variables read by [`Model::from_env`].
pub const URL_ENV: &str = "ASSISTANT_POC_MODEL_URL";
pub const KEY_ENV: &str = "ASSISTANT_POC_API_KEY";
pub const NAME_ENV: &str = "ASSISTANT_POC_MODEL";

/// A configured chat model: the complete chat-completions URL, the bearer key and the model name.
#[derive(Clone)]
pub struct Model {
    url: String,
    key: String,
    name: String,
    client: reqwest::Client,
}

impl std::fmt::Debug for Model {
    // The key is left out on purpose: a debug print must never reveal it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("url", &self.url)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Model {
    /// A model at `url`. `None` when a value is blank (an empty key would match every text in the
    /// leak checks) or the HTTP client cannot be built. Redirects are not followed, so the key is
    /// only ever sent to `url`.
    pub fn new(url: &str, key: &str, name: &str) -> Option<Self> {
        if [url, key, name].iter().any(|v| v.trim().is_empty()) {
            return None;
        }
        Some(Self {
            url: url.to_owned(),
            key: key.to_owned(),
            name: name.to_owned(),
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(60))
                .build()
                .ok()?,
        })
    }

    /// The model named by [`URL_ENV`], [`KEY_ENV`] and [`NAME_ENV`]; `None` if one is missing.
    pub fn from_env() -> Option<Self> {
        let get = |name| env::var(name).ok().filter(|value| !value.trim().is_empty());
        Self::new(&get(URL_ENV)?, &get(KEY_ENV)?, &get(NAME_ENV)?)
    }

    /// Whether `text` contains the API key.
    pub fn leaks(&self, text: &str) -> bool {
        text.contains(&self.key)
    }

    /// Whether any key or string inside `value` contains the API key.
    pub fn leaks_json(&self, value: &Value) -> bool {
        contains_secret(value, &self.key)
    }

    /// The exact JSON body [`Model::send`] posts for `messages`. `schema`, when given, asks for a
    /// strict JSON answer named `mail_extraction`.
    pub fn request(&self, messages: &[Value], schema: Option<Value>) -> Value {
        match schema {
            Some(schema) => self.request_named(messages, "mail_extraction", schema),
            None => json!({"model": self.name, "messages": messages}),
        }
    }

    /// [`Model::request`] asking for a strict JSON answer of `schema`, named `name`.
    pub fn request_named(&self, messages: &[Value], name: &str, schema: Value) -> Value {
        json!({"model": self.name, "messages": messages, "response_format": {"type":"json_schema",
            "json_schema":{"name":name,"strict":true,"schema":schema}}})
    }

    /// Posts `request` as is and returns the text of the first choice. Errors are French messages
    /// meant for the page; they never quote the endpoint's answer.
    pub async fn send(&self, request: &Value) -> Result<String, String> {
        let response = self
            .client
            .post(&self.url)
            .bearer_auth(&self.key)
            .json(request)
            .send()
            .await
            .map_err(|_| "Impossible de joindre le modèle.".to_owned())?;
        if !response.status().is_success() {
            return Err(format!(
                "Le modèle a refusé la requête (HTTP {}).",
                response.status().as_u16()
            ));
        }
        let value: Value = response
            .json()
            .await
            .map_err(|_| "Réponse du modèle illisible.".to_owned())?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("La réponse du modèle ne contient pas de texte.")?;
        // Treat echoed credentials as an error, rather than allowing them into state or the page.
        if self.leaks(content)
            || serde_json::from_str::<Value>(content).is_ok_and(|value| self.leaks_json(&value))
        {
            return Err(
                "La réponse du modèle contient une donnée confidentielle et a été rejetée.".into(),
            );
        }
        Ok(content.to_owned())
    }

    pub async fn completion(&self, messages: &[Value]) -> Result<String, String> {
        self.send(&self.request(messages, None)).await
    }

    pub async fn completion_schema(
        &self,
        messages: &[Value],
        schema: Option<Value>,
    ) -> Result<String, String> {
        self.send(&self.request(messages, schema)).await
    }
}

/// Whether any key or string inside `value` contains `secret`.
pub fn contains_secret(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(text) => text.contains(secret),
        Value::Array(items) => items.iter().any(|item| contains_secret(item, secret)),
        Value::Object(items) => items
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret(item, secret)),
        _ => false,
    }
}

/// The text of a model answer without a surrounding Markdown code fence (```` ```json ```` or
/// ```` ``` ````), trimmed; models add one even when told not to.
pub fn strip_code_fence(content: &str) -> &str {
    let text = content.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text);
    text.strip_suffix("```").unwrap_or(text).trim()
}

/// Parses a model answer as JSON, after [`strip_code_fence`].
pub fn parse_json(content: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(strip_code_fence(content))
}

#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    //! A loopback OpenAI-compatible endpoint that records every request body and answers with
    //! scripted contents.

    use std::sync::{Arc, Mutex};

    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use serde_json::{Value, json};

    /// Each request's `Authorization` header and JSON body, in arrival order.
    pub type Requests = Vec<(Option<String>, Value)>;

    #[derive(Clone, Default)]
    pub struct Fake {
        pub requests: Arc<Mutex<Requests>>,
        pub answers: Arc<Mutex<Vec<(u16, Value)>>>,
    }

    impl Fake {
        pub fn answer(&self, content: &str) {
            self.answers
                .lock()
                .unwrap()
                .push((200, json!({"choices":[{"message":{"content":content}}]})));
        }

        /// Serves on a free loopback port and returns the chat-completions URL.
        pub async fn start(&self) -> String {
            async fn handle(
                State(fake): State<Fake>,
                headers: HeaderMap,
                Json(body): Json<Value>,
            ) -> (axum::http::StatusCode, Json<Value>) {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                fake.requests.lock().unwrap().push((auth, body));
                let (status, answer) = fake.answers.lock().unwrap().remove(0);
                (
                    axum::http::StatusCode::from_u16(status).unwrap(),
                    Json(answer),
                )
            }
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = Router::new()
                .route("/v1/chat/completions", post(handle))
                .with_state(self.clone());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            format!("http://{addr}/v1/chat/completions")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;

    const KEY: &str = "test-only-key";

    #[tokio::test]
    async fn posts_the_exact_request_with_the_bearer_key() {
        let fake = Fake::default();
        fake.answer("bonjour");
        let model = Model::new(&fake.start().await, KEY, "m").unwrap();
        let messages = [json!({"role":"user","content":"salut"})];
        let request = model.request(&messages, Some(json!({"type":"object"})));
        assert_eq!(model.send(&request).await.unwrap(), "bonjour");
        let (auth, body) = fake.requests.lock().unwrap().remove(0);
        assert_eq!(auth.as_deref(), Some("Bearer test-only-key"));
        assert_eq!(body, request);
        assert_eq!(body["model"], "m");
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
        assert!(
            model
                .request(&messages, None)
                .get("response_format")
                .is_none()
        );
    }

    #[tokio::test]
    async fn an_answer_echoing_the_key_is_refused() {
        let fake = Fake::default();
        fake.answer("voici test-only-key");
        fake.answer(r#"{"note":"test-only-key"}"#);
        let model = Model::new(&fake.start().await, KEY, "m").unwrap();
        for _ in 0..2 {
            let error = model.completion(&[]).await.unwrap_err();
            assert!(error.contains("confidentielle"), "{error}");
            assert!(!error.contains(KEY));
        }
    }

    #[tokio::test]
    async fn http_errors_and_missing_text_are_reported_without_the_body() {
        let fake = Fake::default();
        fake.answers
            .lock()
            .unwrap()
            .push((500, json!({"error":"boom test-only-key"})));
        fake.answers
            .lock()
            .unwrap()
            .push((200, json!({"choices":[]})));
        let model = Model::new(&fake.start().await, KEY, "m").unwrap();
        assert_eq!(
            model.completion(&[]).await.unwrap_err(),
            "Le modèle a refusé la requête (HTTP 500)."
        );
        assert!(model.completion(&[]).await.unwrap_err().contains("texte"));
        let unreachable = Model::new("http://127.0.0.1:9/x", KEY, "m").unwrap();
        assert!(
            unreachable
                .completion(&[])
                .await
                .unwrap_err()
                .contains("joindre")
        );
    }

    #[test]
    fn blank_configuration_is_refused_and_debug_hides_the_key() {
        assert!(Model::new("http://x", " ", "m").is_none());
        assert!(Model::new("", KEY, "m").is_none());
        let model = Model::new("http://x", KEY, "m").unwrap();
        assert!(!format!("{model:?}").contains(KEY));
        assert!(model.leaks("a test-only-key b"));
        assert!(model.leaks_json(&json!({"a":[{"test-only-key":1}]})));
        assert!(!model.leaks_json(&json!({"a":[1, "ok"]})));
    }

    #[test]
    fn code_fences_are_stripped_before_parsing() {
        assert_eq!(
            parse_json("```json\n{\"a\":1}\n```").unwrap(),
            json!({"a":1})
        );
        assert_eq!(parse_json("```{\"a\":1}```").unwrap(), json!({"a":1}));
        assert_eq!(parse_json(" {\"a\":1} ").unwrap(), json!({"a":1}));
        assert!(parse_json("pas du json").is_err());
    }
}
