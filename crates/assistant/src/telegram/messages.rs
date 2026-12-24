//! What rendez-vous of extensions tell the owner, sent to his private chat: by the channel's own
//! loop, within its hourly budget, after the quiet hours, and at most once.

use std::path::Path;
use std::time::{Duration, SystemTime};

use assistant_core::display;
use assistant_core::extension::MESSAGES_AN_HOUR;
use assistant_engine::{Outgoing, Sending};
use serde_json::{Value, json};

use super::{ChannelError, Inner, NOTIFY_WINDOW, TOKEN_SECRET, unix_now};

/// The start of the `callback_data` of « Ne plus recevoir ».
pub(super) const SILENCE: &str = "mute:";
/// Past this a message is left to the page: a Telegram set up later would deliver old news.
const STALE: Duration = Duration::from_secs(24 * 3600 + 3600);

/// Whether a message of an extension reaches Telegram from the home of `config_dir`, and nothing
/// else of its settings.
pub(crate) fn reaches_him(config_dir: &Path) -> bool {
    let set = super::config(config_dir)
        .ok()
        .flatten()
        .is_some_and(|config| {
            config.enabled && config.private_chat.is_some() && config.notify.enabled
        });
    let token = || {
        matches!(super::outer_token(), Ok(Some(_)))
            || matches!(crate::secrets::get(config_dir, TOKEN_SECRET), Ok(Some(_)))
    };
    set && token()
}

/// Bosco's words, then the extension's in a quotation: nothing of it can pass for a sentence, a
/// card or a button of Bosco.
fn body(message: &Outgoing, chat_id: i64) -> Value {
    let from = display::visible(&message.extension_title);
    let head = format!("Message de l’extension « {from} » :\n");
    let quoted = format!(
        "{}\n{}",
        display::visible(&message.title),
        display::visible(&message.text)
    );
    let units = |text: &str| text.encode_utf16().count();
    json!({
        "chat_id": chat_id,
        "text": format!("{head}{quoted}"),
        "entities": [{"type": "blockquote", "offset": units(&head), "length": units(&quoted)}],
        "link_preview_options": {"is_disabled": true},
        "reply_markup": {"inline_keyboard": [[{
            "text": "Ne plus recevoir ses messages",
            "callback_data": format!("{SILENCE}{}", message.extension),
        }]]},
    })
}

/// A channel on `engine` and the fake Bot API at `api`, with notifications on.
#[cfg(test)]
pub(crate) async fn test_channel(
    engine: assistant_engine::Engine,
    api: &str,
    state: std::path::PathBuf,
    now: std::sync::Arc<dyn Fn() -> SystemTime + Send + Sync>,
) -> Box<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = ()>>>> {
    let inner = std::sync::Arc::new(Inner {
        config: super::TelegramConfig {
            enabled: true,
            owner_user_id: 7,
            private_chat: Some(7),
            forum: None,
            notify: super::NotifyConfig {
                enabled: true,
                max_per_hour: 6,
            },
            web_url: None,
            quiet_start: "22:00".into(),
            quiet_end: "08:00".into(),
            digest_at: None,
        },
        topics: Default::default(),
        token: "t".into(),
        api: api.to_owned(),
        poll: Duration::ZERO,
        client: reqwest::Client::new(),
        state,
        host: std::sync::Weak::new(),
        engine: std::sync::OnceLock::from(engine),
        backups: Default::default(),
        io: Default::default(),
        busy: Default::default(),
        now,
    });
    Box::new(move || {
        let inner = std::sync::Arc::clone(&inner);
        Box::pin(async move { inner.send_messages().await })
    })
}

/// « Ne plus recevoir » pressed under a message of `extension`.
#[cfg(test)]
pub(crate) async fn test_press_silence(engine: &assistant_engine::Engine, extension: &str) {
    let server = wiremock::MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine.clone();
    let inner = Inner {
        config: super::TelegramConfig {
            enabled: true,
            owner_user_id: 7,
            private_chat: Some(7),
            forum: None,
            notify: Default::default(),
            web_url: None,
            quiet_start: "22:00".into(),
            quiet_end: "08:00".into(),
            digest_at: None,
        },
        topics: Default::default(),
        token: "t".into(),
        api: server.uri(),
        poll: Duration::ZERO,
        client: reqwest::Client::new(),
        state: dir.path().join("state.json"),
        host: std::sync::Weak::new(),
        engine: std::sync::OnceLock::from(engine),
        backups: Default::default(),
        io: Default::default(),
        busy: Default::default(),
        now: std::sync::Arc::new(SystemTime::now),
    };
    let callback = json!({"id": "q", "from": {"id": 7}, "message": {"chat": {"id": 7}, "message_id": 1}, "data": format!("{SILENCE}{extension}")});
    inner.handle_callback(&callback).await.unwrap();
}

impl Inner {
    /// Sends the messages that wait; a failure is logged and the channel goes on answering.
    pub(super) async fn send_messages(&self) {
        if let Err(error) = self.send_messages_once().await {
            tracing::warn!(%error, "Telegram message of an extension");
        }
    }

    async fn send_messages_once(&self) -> Result<(), ChannelError> {
        let Some(chat_id) = self.config.private_chat else {
            return Ok(());
        };
        let notify = self.config.notify;
        if !notify.enabled || self.quiet_now() {
            return Ok(());
        }
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(());
        };
        let failed = |error: assistant_engine::EngineError| ChannelError::Alerts(error.to_string());
        let max = usize::try_from(notify.max_per_hour).unwrap_or(usize::MAX);
        let clock = (self.now)()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let ms = |at: Duration| i64::try_from(at.as_millis()).unwrap_or(i64::MAX);
        for message in engine.waiting_messages().map_err(failed)? {
            let age = ms(clock).saturating_sub(message.created_ms);
            if age > ms(STALE)
                || engine
                    .active_extension(&message.extension)
                    .map_err(failed)?
                    .is_none()
            {
                let dropped = engine.message_came_to(message.id, Sending::Dropped);
                dropped.await.map_err(failed)?;
                continue;
            }
            let hour = ms(clock).saturating_sub(ms(Duration::from_secs(NOTIFY_WINDOW)));
            if engine
                .messages_sent(&message.extension, hour)
                .map_err(failed)?
                >= MESSAGES_AN_HOUR
            {
                continue;
            }
            // The hour's budget of all the automatic messages.
            let now = unix_now();
            let room = self.update_state(|state| {
                state
                    .notices
                    .retain(|at| now.saturating_sub(*at) < NOTIFY_WINDOW);
                let room = state.notices.len() < max;
                if room {
                    state.notices.push(now);
                }
                room
            })?;
            if !room {
                break;
            }
            // Written down before it leaves: a stop in between never sends it twice.
            if !engine
                .claim_message(message.id, ms(clock))
                .await
                .map_err(failed)?
            {
                continue;
            }
            let sent = self.send_ask(&body(&message, chat_id)).await;
            let came = match &sent {
                Ok(()) => Sending::Sent,
                Err(ChannelError::Api(_) | ChannelError::RateLimited(_)) => Sending::Again,
                Err(_) => Sending::Unknown,
            };
            let refused = matches!(came, Sending::Again);
            engine
                .message_came_to(message.id, came)
                .await
                .map_err(failed)?;
            if refused {
                // Nothing reached him: the hour's budget is given back.
                self.update_state(|state| {
                    state.notices.pop();
                })?;
                tracing::warn!("a message of an extension was refused by Telegram");
                continue;
            }
            sent?;
        }
        Ok(())
    }

    /// « Ne plus recevoir »: the rendez-vous goes on, its messages stop.
    pub(super) async fn silence(
        &self,
        extension: &str,
        query_id: &str,
        message: &Value,
    ) -> Result<(), ChannelError> {
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(());
        };
        engine
            .silence_extension(extension, true)
            .await
            .map_err(|error| ChannelError::Alerts(error.to_string()))?;
        let said = "C’est noté. Sa page permet de les recevoir de nouveau.";
        self.answer_callback(query_id, Some(said)).await;
        self.clear_keyboard(message).await;
        Ok(())
    }
}
