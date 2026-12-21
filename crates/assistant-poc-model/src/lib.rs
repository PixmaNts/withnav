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
/// Seconds a model request may take, connection and whole answer included.
pub const TIMEOUT_ENV: &str = "ASSISTANT_POC_MODEL_TIMEOUT_SECS";
/// The request timeout when [`TIMEOUT_ENV`] is unset, blank, zero or not a whole number: a small
/// local model (a quantized 35B MoE on one GPU) can take more than a minute to classify a long
/// mail, which the earlier fixed 60 s cut off.
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

/// The timeout named by `value`, the content of [`TIMEOUT_ENV`]. `Err` carries a French warning
/// for a value that is set but unusable (zero, negative, not a whole number); the caller then uses
/// [`DEFAULT_TIMEOUT_SECS`]. Zero is refused rather than read as "no timeout": a hung endpoint
/// would then hold the request forever.
pub fn parse_timeout(value: Option<&str>) -> Result<Duration, String> {
    let default = Duration::from_secs(DEFAULT_TIMEOUT_SECS);
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(text) => match text.parse::<u64>() {
            Ok(secs) if secs > 0 => Ok(Duration::from_secs(secs)),
            _ => Err(format!(
                "{TIMEOUT_ENV} doit être un nombre entier de secondes supérieur à 0 ; \
                 délai par défaut de {DEFAULT_TIMEOUT_SECS} s utilisé."
            )),
        },
    }
}

/// Why [`Model::complete_validated`] gave up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The request itself failed (unreachable, timeout, HTTP error, unreadable envelope) or the
    /// answer echoed the credential. Not retried: asking again would wait as long, or send the
    /// same data back to an endpoint that just echoed a secret.
    Model(String),
    /// Every answer, the repair included, lacked a JSON object or failed validation. The text is
    /// the last validation error, never the model's answer.
    Invalid(String),
}

/// Why no JSON object could be taken from a model answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractError {
    /// The answer holds no `{`, or none that starts a JSON object.
    NoObject,
    /// The first object is cut off: the answer ends inside it.
    Incomplete,
}

impl ExtractError {
    /// The French message for the page and the repair prompt.
    pub fn message(self) -> &'static str {
        match self {
            Self::NoObject => "Aucun objet JSON dans la réponse.",
            Self::Incomplete => "Réponse JSON incomplète (objet non terminé).",
        }
    }
}

/// A configured chat model: the complete chat-completions URL, the bearer key and the model name.
#[derive(Clone)]
pub struct Model {
    url: String,
    key: String,
    name: String,
    timeout: Duration,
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
    /// A model at `url` with the [`DEFAULT_TIMEOUT_SECS`] timeout. `None` when a value is blank
    /// (an empty key would match every text in the leak checks) or the HTTP client cannot be
    /// built. Redirects are not followed, so the key is only ever sent to `url`.
    pub fn new(url: &str, key: &str, name: &str) -> Option<Self> {
        Self::with_timeout(url, key, name, Duration::from_secs(DEFAULT_TIMEOUT_SECS))
    }

    /// [`Model::new`] with `timeout` for each request, connection and whole answer included.
    pub fn with_timeout(url: &str, key: &str, name: &str, timeout: Duration) -> Option<Self> {
        if [url, key, name].iter().any(|v| v.trim().is_empty()) || timeout.is_zero() {
            return None;
        }
        Some(Self {
            url: url.to_owned(),
            key: key.to_owned(),
            name: name.to_owned(),
            timeout,
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(timeout)
                .build()
                .ok()?,
        })
    }

    /// The model named by [`URL_ENV`], [`KEY_ENV`] and [`NAME_ENV`]; `None` if one is missing.
    /// The timeout comes from [`TIMEOUT_ENV`] (see [`parse_timeout`]); an unusable value is
    /// reported once on stderr and replaced by the default.
    pub fn from_env() -> Option<Self> {
        let get = |name| env::var(name).ok().filter(|value| !value.trim().is_empty());
        let timeout = parse_timeout(env::var(TIMEOUT_ENV).ok().as_deref()).unwrap_or_else(|w| {
            eprintln!("assistant-poc: {w}");
            Duration::from_secs(DEFAULT_TIMEOUT_SECS)
        });
        Self::with_timeout(&get(URL_ENV)?, &get(KEY_ENV)?, &get(NAME_ENV)?, timeout)
    }

    /// The time each request may take.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    fn timed_out(&self) -> String {
        format!(
            "Le modèle n'a pas répondu dans le délai de {} s ({TIMEOUT_ENV}).",
            self.timeout.as_secs_f64().ceil() as u64
        )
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
            .map_err(|error| {
                if error.is_timeout() {
                    self.timed_out()
                } else {
                    "Impossible de joindre le modèle.".to_owned()
                }
            })?;
        if !response.status().is_success() {
            return Err(format!(
                "Le modèle a refusé la requête (HTTP {}).",
                response.status().as_u16()
            ));
        }
        let value: Value = response.json().await.map_err(|error| {
            // The timeout also covers reading the answer, which a slow model streams late.
            if error.is_timeout() {
                self.timed_out()
            } else {
                "Réponse du modèle illisible.".to_owned()
            }
        })?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("La réponse du modèle ne contient pas de texte.")?;
        // Treat echoed credentials as an error, rather than allowing them into state or the page.
        // The extracted object is checked too: a JSON escape (`\u0074…`) hides the key from the
        // plain text check.
        if self.leaks(content)
            || serde_json::from_str::<Value>(content).is_ok_and(|value| self.leaks_json(&value))
            || extract_json(content).is_ok_and(|value| self.leaks_json(&value))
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

    /// Asks for a strict JSON answer of `schema`, named `name`, and returns what `validate` makes
    /// of the first JSON object in the answer (see [`extract_json`]). An answer with no object,
    /// a cut-off object or one `validate` refuses gets exactly one repair round: the answer and
    /// the error are sent back with a request to correct it. `validate` errors must be fixed
    /// texts: they go to the model and to the page, so they must not quote the answer. A request
    /// failure or an echoed credential is never retried ([`Failure::Model`]).
    pub async fn complete_validated<T>(
        &self,
        messages: &[Value],
        name: &str,
        schema: Value,
        validate: impl Fn(&Value) -> Result<T, String>,
    ) -> Result<T, Failure> {
        let mut messages = messages.to_vec();
        let mut error = String::new();
        for attempt in 0..2 {
            let content = self
                .send(&self.request_named(&messages, name, schema.clone()))
                .await
                .map_err(Failure::Model)?;
            error = match extract_json(&content) {
                Ok(value) => match validate(&value) {
                    Ok(result) => return Ok(result),
                    Err(error) => error,
                },
                Err(error) => error.message().to_owned(),
            };
            if attempt == 0 {
                messages.push(json!({"role": "assistant", "content": content}));
                messages.push(json!({"role": "user", "content": format!(
                    "Ta réponse est invalide : {error} Réponds uniquement avec l'objet JSON \
                     demandé, conforme au schéma, sans texte autour."
                )}));
            }
        }
        Err(Failure::Invalid(error))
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

/// Parses a model answer as JSON, after [`strip_code_fence`]; if that fails, the first JSON
/// object in it (see [`extract_json`]), since small models wrap their answer in prose. The error
/// is the one of the whole answer.
pub fn parse_json(content: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(strip_code_fence(content))
        .or_else(|error| extract_json(content).map_err(|_| error))
}

/// The first complete JSON object in a model answer, wherever it is: alone, inside a code fence
/// or among prose, before or after other objects. Each `{` is tried in order as the start of an
/// object; strings are parsed as JSON, so braces inside them are not counted. A `{` that starts
/// no valid JSON (prose such as `{ici}`) is skipped; an object the answer ends inside is
/// [`ExtractError::Incomplete`], since every later `{` belongs to it. What the object holds is
/// not checked: that is the caller's schema validation.
pub fn extract_json(content: &str) -> Result<Value, ExtractError> {
    for (start, _) in content.match_indices('{') {
        let mut stream = serde_json::Deserializer::from_str(&content[start..]).into_iter::<Value>();
        match stream.next() {
            Some(Ok(value @ Value::Object(_))) => return Ok(value),
            Some(Err(error)) if error.is_eof() => return Err(ExtractError::Incomplete),
            _ => {}
        }
    }
    Err(ExtractError::NoObject)
}

#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    //! A loopback OpenAI-compatible endpoint that records every request body and answers with
    //! scripted contents.

    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use serde_json::{Value, json};

    /// Each request's `Authorization` header and JSON body, in arrival order.
    pub type Requests = Vec<(Option<String>, Value)>;

    #[derive(Clone, Default)]
    pub struct Fake {
        pub requests: Arc<Mutex<Requests>>,
        pub answers: Arc<Mutex<Vec<(u16, Value)>>>,
        /// How long every request waits before it is answered; zero by default. A request the
        /// client gave up on still takes its scripted answer once the wait is over.
        pub delay: Arc<Mutex<Duration>>,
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
                let delay = *fake.delay.lock().unwrap();
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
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
    #[test]
    fn the_first_json_object_is_taken_from_prose_and_fences() {
        let ok = |text: &str| extract_json(text).unwrap();
        assert_eq!(
            ok("Voici :\n```json\n{\"a\":1}\n```\nVoilà."),
            json!({"a":1})
        );
        assert_eq!(
            ok("Sure! {\"a\": {\"b\": [1, {\"c\": 2}]}} hope it helps"),
            json!({"a":{"b":[1,{"c":2}]}})
        );
        // Braces and escaped quotes inside strings are not structure.
        assert_eq!(
            ok(r#"{"v":"}{ \"x\" {"} trailing }"#),
            json!({"v":"}{ \"x\" {"})
        );
        // Several objects: the first complete one wins.
        assert_eq!(ok(r#"{"first":1} puis {"second":2}"#), json!({"first":1}));
        // A brace in prose that starts no JSON is skipped.
        assert_eq!(ok(r#"Le format {ici} est : {"a":true}"#), json!({"a":true}));
        assert_eq!(
            extract_json("pas d'objet [1, 2]"),
            Err(ExtractError::NoObject)
        );
        assert_eq!(extract_json(""), Err(ExtractError::NoObject));
        assert_eq!(
            extract_json(r#"{"a": {"b": 1}"#),
            Err(ExtractError::Incomplete)
        );
        assert_eq!(
            extract_json(r#"```json {"a": "coupé"#),
            Err(ExtractError::Incomplete)
        );
        assert_eq!(
            parse_json("Réponse : {\"a\":1} fin").unwrap(),
            json!({"a":1})
        );
        assert!(parse_json("{cassé").is_err());
    }

    #[test]
    fn the_timeout_setting_defaults_to_120_s_and_refuses_zero() {
        let default = Duration::from_secs(DEFAULT_TIMEOUT_SECS);
        assert_eq!(DEFAULT_TIMEOUT_SECS, 120);
        assert_eq!(parse_timeout(None), Ok(default));
        assert_eq!(parse_timeout(Some("  ")), Ok(default));
        assert_eq!(parse_timeout(Some(" 300 ")), Ok(Duration::from_secs(300)));
        for bad in ["0", "-5", "1.5", "deux"] {
            assert!(
                parse_timeout(Some(bad)).unwrap_err().contains(TIMEOUT_ENV),
                "{bad}"
            );
        }
        assert!(Model::with_timeout("http://x", KEY, "m", Duration::ZERO).is_none());
        assert_eq!(Model::new("http://x", KEY, "m").unwrap().timeout(), default);
    }

    fn only_a(value: &Value) -> Result<i64, String> {
        let object = value.as_object().ok_or("Pas un objet.")?;
        if object.len() != 1 {
            return Err("Champs manquants ou inattendus.".into());
        }
        object["a"]
            .as_i64()
            .ok_or_else(|| "Types de champs invalides.".into())
    }

    async fn validated(answers: &[&str]) -> (Result<i64, Failure>, Vec<Value>) {
        let fake = Fake::default();
        for answer in answers {
            fake.answer(answer);
        }
        let model = Model::new(&fake.start().await, KEY, "m").unwrap();
        let messages = [json!({"role":"user","content":"donne a"})];
        let result = model
            .complete_validated(&messages, "only_a", json!({"type":"object"}), only_a)
            .await;
        let bodies = fake
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|(_, b)| b.clone())
            .collect();
        (result, bodies)
    }

    #[tokio::test]
    async fn prose_around_a_valid_object_needs_no_repair() {
        let (result, bodies) =
            validated(&["Bien sûr ! ```json\n{\"a\": 7}\n``` Bonne journée."]).await;
        assert_eq!(result, Ok(7));
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            bodies[0]["response_format"]["json_schema"]["name"],
            "only_a"
        );
        assert_eq!(bodies[0]["response_format"]["json_schema"]["strict"], true);
    }

    #[tokio::test]
    async fn one_repair_round_carries_the_validation_error() {
        for (broken, reason) in [
            (
                r#"{"a": 1, "extra": true}"#,
                "Champs manquants ou inattendus.",
            ),
            (r#"{"a": "un"}"#, "Types de champs invalides."),
            (r#"{"a": 1"#, "incomplète"),
            ("je ne sais pas", "Aucun objet JSON"),
        ] {
            let (result, bodies) = validated(&[broken, r#"{"a": 2}"#]).await;
            assert_eq!(result, Ok(2), "{broken}");
            assert_eq!(bodies.len(), 2);
            let messages = bodies[1]["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[1], json!({"role":"assistant","content":broken}));
            let repair = messages[2]["content"].as_str().unwrap();
            assert!(repair.contains(reason), "{repair}");
            assert_eq!(bodies[1]["response_format"], bodies[0]["response_format"]);
        }
    }

    #[tokio::test]
    async fn a_second_invalid_answer_fails_without_a_third_call() {
        let (result, bodies) = validated(&["{\"a\": \"x\"}", "toujours rien", "{\"a\": 3}"]).await;
        assert_eq!(
            result,
            Err(Failure::Invalid("Aucun objet JSON dans la réponse.".into()))
        );
        assert_eq!(bodies.len(), 2);
    }

    #[tokio::test]
    async fn request_failures_and_echoed_keys_are_not_retried() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push((503, json!({})));
        // The key hidden behind a JSON escape, inside prose.
        fake.answer(r#"Voici {"a": "\u0074est-only-key"}"#);
        let model = Model::new(&fake.start().await, KEY, "m").unwrap();
        let ask = || model.complete_validated(&[], "only_a", json!({}), only_a);
        assert_eq!(
            ask().await,
            Err(Failure::Model(
                "Le modèle a refusé la requête (HTTP 503).".into()
            ))
        );
        let Err(Failure::Model(error)) = ask().await else {
            panic!("leak accepted")
        };
        assert!(
            error.contains("confidentielle") && !error.contains(KEY),
            "{error}"
        );
        assert_eq!(fake.requests.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_slow_model_times_out_with_a_clear_error() {
        let fake = Fake::default();
        *fake.delay.lock().unwrap() = Duration::from_secs(5);
        fake.answer(r#"{"a": 1}"#);
        let model =
            Model::with_timeout(&fake.start().await, KEY, "m", Duration::from_millis(200)).unwrap();
        let started = std::time::Instant::now();
        let result = model
            .complete_validated(&[], "only_a", json!({}), only_a)
            .await;
        assert!(started.elapsed() < Duration::from_secs(4));
        let Err(Failure::Model(error)) = result else {
            panic!("{result:?}")
        };
        assert!(
            error.contains("délai") && error.contains(TIMEOUT_ENV),
            "{error}"
        );
        assert!(!error.contains("joindre"));
        assert_eq!(
            fake.requests.lock().unwrap().len(),
            1,
            "a timeout is not retried"
        );
    }
}
