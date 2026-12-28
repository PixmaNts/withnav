//! The Bot API transport: one HTTP client, the calls with their retry rules, and the edits under
//! a question. Errors and logs never hold the URL, which holds the token.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::place::Target;
use super::{CHUNK, Inner, MAX_RETRY_WAIT, SEND_ATTEMPTS};

/// The environment variable that overrides the Bot API address, for a test's local fake: only a
/// loopback `http` address is accepted.
pub const API_ENV: &str = "BOSCO_TELEGRAM_API";

/// The Bot API.
pub(super) const API: &str = "https://api.telegram.org";

/// The Bot API address: [`API`], or the override from [`API_ENV`] when set. The override exists
/// for a test's local fake, so it is accepted only as a loopback `http` address without path,
/// query, fragment or user info; anything else refuses the channel rather than send the token
/// elsewhere. An explicit default port is normalized away by the URL parser, so the scheme's
/// known default counts as the port.
pub(super) fn bot_api(api: Option<String>) -> Result<String, String> {
    let Some(api) = api else {
        return Ok(API.to_owned());
    };
    let url = reqwest::Url::parse(&api).map_err(|_| refused_api())?;
    let ok = url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        && url.port_or_known_default().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none();
    if !ok {
        return Err(refused_api());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// A refused value for [`API_ENV`]: only a loopback `http` address is accepted.
fn refused_api() -> String {
    format!(
        "{API_ENV} accepts only a loopback http address \
         (http://127.0.0.1:<port> or http://[::1]:<port>)"
    )
}

/// The [`API_ENV`] value as read from the environment: unset is `None`; a value that is not
/// valid Unicode is refused like a bad address, naming the variable, never treated as absent.
pub(super) fn api_override(value: Option<OsString>) -> Result<Option<String>, String> {
    value
        .map(|value| value.into_string().map_err(|_| refused_api()))
        .transpose()
}

/// A failure the channel reports, never holding the token.
#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("Telegram request failed: {0}")]
    Request(String),
    /// No connection could be made: nothing left.
    #[error("Telegram request failed: {0}")]
    Unreachable(String),
    #[error("Telegram answered: {0}")]
    Api(String),
    #[error("Telegram asked to wait {0:?}")]
    RateLimited(Duration),
    #[error("the channel's state at {0}: {1}")]
    State(PathBuf, String),
    #[error("reading the engine: {0}")]
    Engine(String),
    #[error("reading a conversation: {0}")]
    Conversation(#[from] withnav_harness::error::ServerError),
    #[error("Bosco is stopping")]
    Stopped,
}

/// Why one Bot API call failed; never holding the token.
pub(super) enum BotError {
    Request(String),
    Unreachable(String),
    RateLimited(Duration),
    Refused { code: u64, description: String },
}

/// The channel's HTTP client whose calls wait `timeout` at most.
pub(super) fn bot_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(timeout)
        // A connection that never completes is one that was not made: nothing left.
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.without_url().to_string())
}

/// One Bot API call, for the channel and for the setup page's probes.
pub(super) async fn bot_call(
    client: &reqwest::Client,
    api: &str,
    token: &str,
    method: &str,
    body: &Value,
) -> Result<Value, BotError> {
    let url = format!("{api}/bot{token}/{method}");
    let response = client.post(url).json(body).send().await.map_err(|e| {
        if e.is_connect() {
            BotError::Unreachable(e.without_url().to_string())
        } else {
            BotError::Request(e.without_url().to_string())
        }
    })?;
    let status = response.status();
    let answer: Value = response
        .json()
        .await
        .map_err(|e| BotError::Request(e.without_url().to_string()))?;
    if answer["ok"] == true {
        return Ok(answer["result"].clone());
    }
    if status.as_u16() == 429 || answer["error_code"] == 429 {
        let wait = answer["parameters"]["retry_after"].as_u64().unwrap_or(1);
        return Err(BotError::RateLimited(Duration::from_secs(wait)));
    }
    let description = answer["description"].as_str().unwrap_or("not ok");
    Err(BotError::Refused {
        code: answer["error_code"]
            .as_u64()
            .unwrap_or_else(|| status.as_u16().into()),
        description: description.replace(token, "[token]"),
    })
}

/// Where `message` lives: its chat and its id, when Telegram sent both.
fn message_ref(message: &Value) -> Option<(i64, i64)> {
    Some((
        message.pointer("/chat/id")?.as_i64()?,
        message.get("message_id")?.as_i64()?,
    ))
}

/// Whether the send failed before anything reached Telegram, so trying again is safe.
pub(super) fn nothing_left(sent: &Result<(), ChannelError>) -> bool {
    matches!(
        sent,
        Err(ChannelError::Unreachable(_) | ChannelError::RateLimited(_))
    )
}

/// The `sendMessage` body of `text` in `target`, with no link preview.
pub(super) fn message_body(target: &Target, text: &str) -> Value {
    let mut body = json!({
        "chat_id": target.chat_id,
        "text": text,
        "link_preview_options": {"is_disabled": true},
    });
    if let Some(topic) = target.topic {
        body["message_thread_id"] = json!(topic);
    }
    body
}

impl Inner {
    /// One Bot API call, tried again when nothing left: [`SEND_ATTEMPTS`] times at most, after
    /// the wait the Bot API names when it answers 429 (the bot sends too fast), and not at all
    /// when that wait is longer than [`MAX_RETRY_WAIT`], where the try ends, or after [`RETRY`]
    /// when no connection could be made.
    pub(super) async fn retried_call(
        &self,
        method: &str,
        body: &Value,
    ) -> Result<Value, ChannelError> {
        let mut attempt = 1;
        loop {
            match self.call(method, body).await {
                Err(ChannelError::Unreachable(_)) if attempt < SEND_ATTEMPTS => {
                    attempt += 1;
                    tokio::time::sleep(self.retry).await;
                }
                Err(ChannelError::RateLimited(wait))
                    if attempt < SEND_ATTEMPTS && wait <= MAX_RETRY_WAIT =>
                {
                    attempt += 1;
                    tokio::time::sleep(wait).await;
                }
                other => return other,
            }
        }
    }

    /// One `sendMessage`, sent like any message.
    pub(super) async fn send_message(&self, body: &Value) -> Result<Value, ChannelError> {
        self.retried_call("sendMessage", body).await
    }

    /// Acknowledges a callback so Telegram stops the spinner; best effort, never a failure.
    pub(super) async fn answer_callback(&self, query_id: &str, text: Option<&str>) {
        let mut body = json!({"callback_query_id": query_id});
        if let Some(text) = text {
            body["text"] = json!(text);
        }
        if let Err(error) = self.call("answerCallbackQuery", &body).await {
            tracing::warn!(%error, "a callback acknowledgement was not delivered");
        }
    }

    /// Removes a question's keyboard once it is settled; best effort, never a failure.
    pub(super) async fn clear_keyboard(&self, message: &Value) {
        let Some((chat_id, message_id)) = message_ref(message) else {
            return;
        };
        let body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "reply_markup": {"inline_keyboard": []},
        });
        if let Err(error) = self.call("editMessageReplyMarkup", &body).await {
            tracing::warn!(%error, "a step's question's keyboard was not cleared");
        }
    }

    /// Writes what was decided under the question and removes its buttons; best effort.
    pub(super) async fn settle(&self, message: &Value, said: &str) {
        let (Some((chat_id, message_id)), Some(text)) =
            (message_ref(message), message["text"].as_str())
        else {
            return self.clear_keyboard(message).await;
        };
        let mut body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": format!("{text}\n\n{said}"),
            "reply_markup": {"inline_keyboard": []},
            "link_preview_options": {"is_disabled": true},
        });
        if message["entities"].is_array() {
            body["entities"] = message["entities"].clone();
        }
        if let Err(error) = self.call("editMessageText", &body).await {
            tracing::warn!(%error, "a permission question was not rewritten");
            self.clear_keyboard(message).await;
        }
    }

    pub(super) async fn updates(
        &self,
        offset: Option<i64>,
        wait: Duration,
    ) -> Result<Vec<Value>, ChannelError> {
        let mut body =
            json!({"timeout": wait.as_secs(), "allowed_updates": ["message", "callback_query"]});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        match self.call("getUpdates", &body).await? {
            Value::Array(updates) => Ok(updates),
            _ => Err(ChannelError::Api("getUpdates returned no list".into())),
        }
    }

    /// Sends `text` to `target`, in parts within Telegram's limit.
    pub(super) async fn send(&self, target: &Target, text: &str) -> Result<(), ChannelError> {
        let chars: Vec<char> = text.chars().collect();
        for (index, part) in chars.chunks(CHUNK).enumerate() {
            let part: String = part.iter().collect();
            self.send_part(target, &part)
                .await
                .map_err(|error| match error {
                    // Earlier parts arrived: the whole is not to be sent again.
                    error if index > 0 => ChannelError::Request(error.to_string()),
                    error => error,
                })?;
        }
        Ok(())
    }

    /// One part of a text, sent like any message ([`Self::send_message`]).
    async fn send_part(&self, target: &Target, part: &str) -> Result<(), ChannelError> {
        let mut body = json!({"chat_id": target.chat_id, "text": part});
        if let Some(topic) = target.topic {
            body["message_thread_id"] = json!(topic);
        }
        self.send_message(&body).await.map(|_| ())
    }

    /// One Bot API call; its errors never hold the URL, which holds the token.
    pub(super) async fn call(&self, method: &str, body: &Value) -> Result<Value, ChannelError> {
        bot_call(&self.client, &self.api, &self.token, method, body)
            .await
            .map_err(|error| match error {
                BotError::Request(error) => ChannelError::Request(error),
                BotError::Unreachable(error) => ChannelError::Unreachable(error),
                BotError::RateLimited(wait) => ChannelError::RateLimited(wait),
                // Telegram's own fault, or a token to correct: the same call may pass later.
                BotError::Refused { code, description } if code >= 500 || code == 401 => {
                    ChannelError::Request(format!("{method}: {description}"))
                }
                BotError::Refused { description, .. } => {
                    ChannelError::Api(format!("{method}: {description}"))
                }
            })
    }
}
