//! What rendez-vous of extensions tell the owner, sent to his private chat: by the channel's own
//! loop once Bosco has said what it had to, within its hourly budget, outside the quiet hours, and
//! at most once.

use std::path::Path;
use std::time::{Duration, SystemTime};

use assistant_core::display;
use assistant_core::extension::MESSAGES_AN_HOUR;
use assistant_engine::{Outgoing, Sending};
use serde_json::{Value, json};

use super::{
    ChannelError, Inner, MAX_RETRY_WAIT, NOTIFY_WINDOW, SEND_ATTEMPTS, TOKEN_SECRET, unix_now,
};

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

/// The most characters of an extension's title in Bosco's own line.
const FROM: usize = 30;

/// The title as Bosco's line names it: one short line, with what shows nothing and the quotation
/// marks written out, so that a title written by a model cannot close them and speak as Bosco.
fn named(title: &str) -> String {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(FROM).collect();
    let mut out = display::exact(&short);
    for mark in ['«', '»', '"', '“', '”'] {
        out = out.replace(mark, &format!("⟨U+{:04X}⟩", u32::from(mark)));
    }
    if short.len() < line.len() {
        out.push('…');
    }
    out
}

/// Bosco's words, then the extension's in a block where Telegram makes no address, command or
/// mention pressable: nothing of it can pass for a sentence, a card or a button of Bosco.
fn body(message: &Outgoing, chat_id: i64) -> Value {
    let from = named(&message.extension_title);
    let opening = "Message de l’extension « ";
    let head = format!("{opening}{from} » :\n");
    let quoted = format!(
        "{}\n{}",
        display::visible(&message.title),
        display::visible(&message.text)
    );
    let units = |text: &str| text.encode_utf16().count();
    json!({
        "chat_id": chat_id,
        "text": format!("{head}{quoted}"),
        "entities": [
            {"type": "code", "offset": units(opening), "length": units(&from)},
            {"type": "pre", "offset": units(&head), "length": units(&quoted)},
        ],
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
    max_per_hour: u32,
) -> Box<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = ()>>>> {
    let inner = std::sync::Arc::new(Inner {
        config: super::TelegramConfig {
            enabled: true,
            owner_user_id: 7,
            private_chat: Some(7),
            forum: None,
            notify: super::NotifyConfig {
                enabled: true,
                max_per_hour,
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
        retry: super::RETRY,
        download_timeout: Duration::from_secs(30),
        keep_free: crate::web::KEEP_FREE,
        before_submit: None,
        albums: Default::default(),
        cards: Default::default(),
        ours: Default::default(),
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
    let inner = std::sync::Arc::new(Inner {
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
        retry: super::RETRY,
        download_timeout: Duration::from_secs(30),
        keep_free: crate::web::KEEP_FREE,
        before_submit: None,
        albums: Default::default(),
        cards: Default::default(),
        ours: Default::default(),
    });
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
        // Never the last place of the hour, which stays for what Bosco itself has to say; with a
        // limit of one, only an hour nothing has left in.
        let max = usize::try_from(notify.max_per_hour).unwrap_or(usize::MAX);
        let max = max.saturating_sub(1).max(1);
        let ms = |at: Duration| i64::try_from(at.as_millis()).unwrap_or(i64::MAX);
        for message in engine.waiting_messages().map_err(failed)? {
            // Read before each: the quiet hours may begin while a batch leaves.
            if self.quiet_now() {
                break;
            }
            let clock = (self.now)()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            if ms(clock).saturating_sub(message.created_ms) > ms(STALE) {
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
            let give_back = || {
                self.update_state(|state| {
                    state.notices.pop();
                })
            };
            // Written down before it leaves: a stop in between never sends it twice.
            if !engine
                .claim_message(message.id, ms(clock))
                .await
                .map_err(failed)?
            {
                give_back()?;
                continue;
            }
            let still = || engine.may_still_leave(message.id).map_err(failed);
            let sent = self.send_message(&body(&message, chat_id), still).await;
            let came = match &sent {
                Ok(true) => Sending::Sent,
                Ok(false) => Sending::Dropped,
                Err(
                    ChannelError::Api(_)
                    | ChannelError::Unreachable(_)
                    | ChannelError::RateLimited(_),
                ) => Sending::Again,
                Err(_) => Sending::Unknown,
            };
            let refused = matches!(came, Sending::Again | Sending::Dropped);
            engine
                .message_came_to(message.id, came)
                .await
                .map_err(failed)?;
            if refused {
                // Nothing reached him: the hour's budget is given back.
                give_back()?;
                tracing::warn!("a message of an extension did not leave");
                continue;
            }
            sent.map(|_| ())?;
        }
        Ok(())
    }

    /// One `sendMessage`, tried again after the wait Telegram names, but never into the quiet
    /// hours; `false` when after that wait the message may no longer leave.
    async fn send_message(
        &self,
        body: &Value,
        still: impl Fn() -> Result<bool, ChannelError>,
    ) -> Result<bool, ChannelError> {
        let mut attempt = 1;
        loop {
            match self.call("sendMessage", body).await {
                Err(ChannelError::RateLimited(wait))
                    if attempt < SEND_ATTEMPTS && wait <= MAX_RETRY_WAIT =>
                {
                    attempt += 1;
                    tokio::time::sleep(wait).await;
                    if self.quiet_now() {
                        return Err(ChannelError::RateLimited(wait));
                    }
                    if !still()? {
                        return Ok(false);
                    }
                }
                other => return other.map(|_| true),
            }
        }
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
