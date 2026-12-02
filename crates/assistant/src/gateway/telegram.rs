//! Single-worker Telegram Bot API long polling and durable delivery.

use crate::domain::{Decision, DecisionStatus, DomainStore, Error as DomainError, ReminderStatus};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use time::OffsetDateTime;

const DAY: i64 = 86_400;

fn elapsed_since(now: i64, started: Instant) -> i64 {
    now.saturating_add(i64::try_from(started.elapsed().as_secs()).unwrap_or(i64::MAX))
}

/// One private forum supergroup. Topic 1 (or no thread ID) is reserved for General.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TelegramConfig {
    pub owner_id: i64,
    pub group_id: i64,
    #[serde(default)]
    pub topics: BTreeMap<i64, String>,
}

/// Durable input to the host, not a model turn or a grant of additional privileges.
#[derive(Debug, Deserialize, Serialize)]
pub struct OwnerInstruction {
    pub update_id: i64,
    pub owner_id: i64,
    pub chat_id: i64,
    pub message_id: i64,
    pub topic_id: i64,
    pub persona_id: String,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct TelegramHealth {
    pub status: &'static str,
    pub error: Option<&'static str>,
    pub last_poll_at: Option<i64>,
    pub gap_at: Option<i64>,
    pub retry_at: i64,
    pub ambiguous_sends: i64,
    pub failed_deliveries: i64,
    pub queued_instructions: i64,
    pub repair_needed: Vec<RepairTarget>,
}

/// A target that requires its Telegram configuration or membership to be repaired.
#[derive(Debug, Serialize)]
pub struct RepairTarget {
    pub kind: String,
    pub chat_id: Option<i64>,
    pub topic_id: Option<i64>,
    pub persona_id: Option<String>,
}

impl TelegramHealth {
    /// Read persisted health without contending for the worker lock or changing the database.
    pub fn read(path: &Path, enabled: bool) -> Result<Self> {
        match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
            Ok(db) => Self::from_db(Some(&db), enabled),
            Err(_) if !path.try_exists()? => Self::from_db(None, enabled),
            Err(e) => Err(e.into()),
        }
    }

    fn from_db(db: Option<&Connection>, enabled: bool) -> Result<Self> {
        let mut health = Self {
            status: if enabled { "unchecked" } else { "disabled" },
            error: None,
            last_poll_at: None,
            gap_at: None,
            retry_at: 0,
            ambiguous_sends: 0,
            failed_deliveries: 0,
            queued_instructions: 0,
            repair_needed: Vec::new(),
        };
        let Some(db) = db else {
            return Ok(health);
        };
        if !db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name='telegram_state')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(health);
        }
        let (status, last_poll, gap, retry): (String, _, _, _) = db.query_row(
            "SELECT status,last_poll,gap_at,retry_at FROM telegram_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        if enabled {
            health.status = match status.as_str() {
                "ok" => "ok",
                "rate_limited" => "rate_limited",
                _ => "unchecked",
            };
            if status == "callback_ack_failed" {
                health.error = Some(
                    "Telegram callback acknowledgement failed. The update was committed and will not be replayed; check the decision's current state if the button did not confirm.",
                );
            }
        }
        (health.last_poll_at, health.gap_at, health.retry_at) = (last_poll, gap, retry);
        (health.ambiguous_sends, health.failed_deliveries) = db.query_row("SELECT count(*) FILTER(WHERE state='ambiguous'), count(*) FILTER(WHERE state='failed') FROM telegram_outbox", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        health.queued_instructions = db.query_row(
            "SELECT count(*) FROM telegram_inbox WHERE instruction IS NOT NULL AND consumed=0",
            [],
            |r| r.get(0),
        )?;
        let has_repairs: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name='telegram_repairs')",
            [],
            |r| r.get(0),
        )?;
        if has_repairs {
            let mut stmt = db.prepare("SELECT kind,chat,topic,persona FROM telegram_repairs ORDER BY kind,chat,topic,persona")?;
            health.repair_needed = stmt
                .query_map([], |r| {
                    Ok(RepairTarget {
                        kind: r.get(0)?,
                        chat_id: r.get(1)?,
                        topic_id: r.get(2)?,
                        persona_id: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        }
        Ok(health)
    }
}

pub const TOKEN_ENV: &str = "ASSISTANT_TELEGRAM_BOT_TOKEN";
const BOT_API: &str = "https://api.telegram.org";

pub fn token_from_env() -> Result<Option<String>> {
    match std::env::var(TOKEN_ENV) {
        Ok(token) => Ok((!token.is_empty()).then_some(token)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => anyhow::bail!("{TOKEN_ENV} is not valid Unicode"),
    }
}

/// Inspect bot identity and IDs of messages still in Telegram's queue without acknowledging them.
/// Stop the worker first: Telegram allows only one outstanding getUpdates request per bot.
pub async fn whoami(token: &str) -> Result<Value> {
    whoami_at(token, BOT_API).await
}

async fn whoami_at(token: &str, base: &str) -> Result<Value> {
    let bot = Bot::new(token, base)?;
    let me = bot
        .call("getMe", json!({}), 8)
        .await
        .map_err(|_| anyhow::anyhow!("Telegram getMe failed"))?;
    // No offset or allowed_updates: neither acknowledge messages nor change subscription settings.
    let pending = bot
        .call("getUpdates", json!({"timeout":0}), 8)
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "Telegram ID discovery failed; stop other pollers and check that no webhook is set"
            )
        })?;
    let updates = pending
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("invalid Telegram update batch"))?;
    let mut ids = std::collections::BTreeSet::new();
    for update in updates {
        let (user, message) = if update["callback_query"].is_object() {
            (
                &update["callback_query"]["from"],
                &update["callback_query"]["message"],
            )
        } else {
            (&update["message"]["from"], &update["message"])
        };
        if let (Some(user), Some(chat)) = (user["id"].as_i64(), message["chat"]["id"].as_i64()) {
            ids.insert((user, chat, message["message_thread_id"].as_i64()));
        }
    }
    Ok(
        json!({"bot_id":me["id"],"bot_username":me["username"], "observed":ids.into_iter().map(|(user_id,chat_id,topic_id)| json!({"user_id":user_id,"chat_id":chat_id,"topic_id":topic_id})).collect::<Vec<_>>()}),
    )
}

#[derive(Debug, PartialEq, Eq)]
enum ApiError {
    Rate(i64),
    Retry,
    Uncertain,
    Rejected,
    DeadChat,
    DeadTopic,
}

struct Bot {
    client: reqwest::Client,
    endpoint: String,
}

struct Delivery {
    key: String,
    chat: i64,
    topic: i64,
    text: String,
    decision: Option<String>,
    message: Option<i64>,
    attempts: u32,
}

pub(crate) fn bounded_text(text: &str, max: usize) -> String {
    let mut remaining = max;
    text.chars()
        .take_while(|c| match remaining.checked_sub(c.len_utf16()) {
            Some(left) => {
                remaining = left;
                true
            }
            None => false,
        })
        .collect()
}

fn decision_text(text: &str, max: usize) -> String {
    const NOTE: &str = "\n\n[Shortened; full details in the web app.]";
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    format!(
        "{}{NOTE}",
        bounded_text(text, max.saturating_sub(NOTE.encode_utf16().count()))
    )
}

impl Bot {
    fn new(token: &str, base: &str) -> Result<Self> {
        ensure!(
            token.contains(':')
                && token
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b":_-".contains(&c)),
            "invalid Telegram bot token"
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| anyhow::anyhow!("could not build Telegram client"))?;
        Ok(Self {
            client,
            endpoint: format!("{base}/bot{token}"),
        })
    }

    async fn call(&self, method: &str, body: Value, timeout: u64) -> Result<Value, ApiError> {
        // Never propagate reqwest errors (their URL contains the credential).
        let response = self
            .client
            .post(format!("{}/{method}", self.endpoint))
            .timeout(Duration::from_secs(timeout))
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    ApiError::Retry
                } else {
                    ApiError::Uncertain
                }
            })?;
        let status = response.status();
        if status.is_server_error() || status.is_redirection() {
            return Err(ApiError::Uncertain);
        }
        let envelope = response.json::<Value>().await;
        if status.as_u16() == 429 || envelope.as_ref().is_ok_and(|v| v["error_code"] == 429) {
            return Err(ApiError::Rate(
                envelope
                    .ok()
                    .and_then(|v| v["parameters"]["retry_after"].as_i64())
                    .unwrap_or(30)
                    .max(1),
            ));
        }
        let envelope = envelope.map_err(|_| ApiError::Uncertain)?;
        if status.is_success() && envelope["ok"] == true && !envelope["result"].is_null() {
            return Ok(envelope["result"].clone());
        }
        if method == "editMessageText"
            && status.as_u16() == 400
            && envelope["description"]
                .as_str()
                .is_some_and(|s| s.starts_with("Bad Request: message is not modified"))
        {
            return Ok(Value::Bool(true));
        }
        if envelope["ok"] == false
            && envelope["error_code"]
                .as_i64()
                .is_some_and(|code| (400..500).contains(&code))
        {
            let description = envelope["description"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if description.contains("message thread not found")
                || description.contains("topic_closed")
                || description.contains("topic is closed")
                || description.contains("forum topic was closed")
            {
                return Err(ApiError::DeadTopic);
            }
            if description.contains("chat not found")
                || description.contains("bot was kicked")
                || description.contains("bot is not a member")
                || description.contains("bot was blocked")
            {
                return Err(ApiError::DeadChat);
            }
            return Err(ApiError::Rejected);
        }
        Err(ApiError::Uncertain)
    }
}

/// Where a persona's answer to an owner instruction goes: the chat and topic the instruction
/// came from, for the owner who wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyTarget {
    pub owner_id: i64,
    pub chat_id: i64,
    pub topic_id: i64,
}

impl From<&OwnerInstruction> for ReplyTarget {
    fn from(value: &OwnerInstruction) -> Self {
        Self {
            owner_id: value.owner_id,
            chat_id: value.chat_id,
            topic_id: value.topic_id,
        }
    }
}

/// Queues `text` once per `key` for `target`'s topic, inside the caller's transaction on the
/// gateway's database, so the answer and its delivery record commit together. The worker sends
/// it like any notification: a send whose outcome is unknown is recorded as ambiguous and never
/// resent, so the owner may, rarely, see it zero times after a crash, never twice.
pub(crate) fn enqueue_reply_in(
    conn: &Connection,
    key: &str,
    target: ReplyTarget,
    text: &str,
) -> rusqlite::Result<()> {
    let mut body = bounded_text(text.trim(), 4000);
    if body.is_empty() {
        body = "(empty answer)".into();
    } else if body.len() < text.trim().len() {
        body.push_str("\n\n[Shortened; the full answer is in the web app.]");
    }
    conn.execute(
        "INSERT OR IGNORE INTO telegram_outbox(key,owner,chat,topic,text) VALUES(?,?,?,?,?)",
        params![
            format!("notification:{key}"),
            target.owner_id,
            target.chat_id,
            target.topic_id,
            body
        ],
    )?;
    Ok(())
}

/// Open only one worker per database, including across processes. Local state is in work.db.
pub struct TelegramGateway {
    _lock: File,
    db: Connection,
    path: PathBuf,
    config: TelegramConfig,
    bot: Option<Bot>,
}

impl TelegramGateway {
    pub fn open(path: &Path, config: TelegramConfig, token: Option<&str>) -> Result<Self> {
        Self::open_at(path, config, token, BOT_API)
    }

    pub fn open_at(
        path: &Path,
        config: TelegramConfig,
        token: Option<&str>,
        base: &str,
    ) -> Result<Self> {
        let url = reqwest::Url::parse(base)?;
        let loopback = url
            .host_str()
            .and_then(|s| s.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        ensure!(
            base == BOT_API
                || (url.scheme() == "http"
                    && loopback
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()),
            "Telegram API base must be the official endpoint or numeric loopback HTTP"
        );
        let bot = token
            .filter(|t| !t.is_empty())
            .map(|t| Bot::new(t, base))
            .transpose()?;
        if bot.is_some() {
            ensure!(
                config.owner_id > 0 && config.group_id < 0,
                "Telegram requires an owner and forum group ID"
            );
            let mut seen = std::collections::BTreeSet::new();
            ensure!(
                config.topics.iter().all(|(id, persona)| *id > 1
                    && !persona.trim().is_empty()
                    && persona != "coordinator"
                    && seen.insert(persona)),
                "invalid or duplicate Telegram topic mapping"
            );
        }
        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".telegram.lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path)?;
        lock.try_lock().map_err(|_| {
            anyhow::anyhow!(
                "Telegram worker already holds the database lock or locking is unavailable"
            )
        })?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS telegram_state (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), offset_id INTEGER,
            last_poll INTEGER, gap_at INTEGER, retry_at INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'unchecked', last_update INTEGER);
            INSERT OR IGNORE INTO telegram_state(singleton) VALUES(1);
            CREATE TABLE IF NOT EXISTS telegram_inbox (
                seq INTEGER PRIMARY KEY, update_id INTEGER NOT NULL, received_at INTEGER NOT NULL,
                outcome TEXT NOT NULL, instruction TEXT, consumed INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS telegram_outbox (
                key TEXT PRIMARY KEY, owner INTEGER NOT NULL, chat INTEGER NOT NULL, topic INTEGER NOT NULL,
                text TEXT NOT NULL, decision TEXT UNIQUE, message INTEGER, state TEXT NOT NULL DEFAULT 'queued',
                attempts INTEGER NOT NULL DEFAULT 0, retry_at INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS telegram_tokens (
                token TEXT PRIMARY KEY, key TEXT NOT NULL, choice TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS telegram_repairs (
                key TEXT PRIMARY KEY, kind TEXT NOT NULL, chat INTEGER, topic INTEGER, persona TEXT);
            CREATE TABLE IF NOT EXISTS telegram_repair_deliveries (
                repair_key TEXT NOT NULL, delivery_key TEXT NOT NULL, PRIMARY KEY(repair_key,delivery_key));")?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS telegram_bot (id TEXT PRIMARY KEY, singleton INTEGER UNIQUE CHECK(singleton=1));")?;
        if let Some((id, _)) = token.and_then(|t| t.split_once(':')) {
            ensure!(
                !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()),
                "invalid Telegram bot ID"
            );
            db.execute("INSERT OR IGNORE INTO telegram_bot VALUES(?,1)", [id])?;
            let stored: String = db.query_row("SELECT id FROM telegram_bot", [], |r| r.get(0))?;
            ensure!(
                stored == id,
                "Telegram work database belongs to a different bot"
            );
        }
        // A crash after the in-flight write may have happened after Telegram accepted the send.
        db.execute(
            "UPDATE telegram_outbox SET state='ambiguous' WHERE state='sending'",
            [],
        )?;
        Ok(Self {
            _lock: lock,
            db,
            path: path.into(),
            config,
            bot,
        })
    }

    pub fn health(&self) -> Result<TelegramHealth> {
        TelegramHealth::from_db(Some(&self.db), self.bot.is_some())
    }

    /// Retry only sends Telegram definitely rejected for an inaccessible destination. The caller
    /// must have repaired the destination first. Ambiguous sends are never included.
    pub fn retry_repaired_target(&mut self, chat: i64, topic: Option<i64>) -> Result<usize> {
        ensure!(
            chat == self.config.group_id,
            "Telegram chat no longer matches configuration"
        );
        let (kind, key) = if let Some(topic) = topic {
            ensure!(
                topic == 1 || self.config.topics.contains_key(&topic),
                "Telegram topic no longer matches configuration"
            );
            ("dead_topic", format!("dead_topic:{chat}:{topic}"))
        } else {
            ("dead_chat", format!("dead_chat:{chat}:0"))
        };
        let tx = self.db.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM telegram_repairs WHERE key=?)",
            [&key],
            |r| r.get(0),
        )?;
        ensure!(exists, "Telegram target does not need repair");
        let changed = if kind == "dead_topic" {
            tx.execute("UPDATE telegram_outbox SET state=CASE WHEN message IS NULL THEN 'queued' ELSE 'sent' END, retry_at=0 WHERE state='failed' AND chat=? AND topic=? AND key IN (SELECT delivery_key FROM telegram_repair_deliveries WHERE repair_key=?)", params![chat,topic,&key])?
        } else {
            tx.execute("UPDATE telegram_outbox SET state=CASE WHEN message IS NULL THEN 'queued' ELSE 'sent' END, retry_at=0 WHERE state='failed' AND chat=? AND key IN (SELECT delivery_key FROM telegram_repair_deliveries WHERE repair_key=?)", params![chat,&key])?
        };
        tx.execute(
            "DELETE FROM telegram_repair_deliveries WHERE repair_key=?",
            [&key],
        )?;
        tx.execute("DELETE FROM telegram_repairs WHERE key=?", [&key])?;
        tx.commit()?;
        Ok(changed)
    }

    /// Reconcile durable decisions, fired reminders and today's digest into delivery intents.
    pub fn reconcile(&mut self, due_digest: Option<(&str, &str)>) -> Result<()> {
        if self.bot.is_none() {
            return Ok(());
        }
        let domain = DomainStore::open(&self.path)?;
        let mut unmapped = std::collections::BTreeSet::new();
        let mut mismatched = std::collections::BTreeSet::new();
        for decision in domain.decisions()? {
            if decision.status == DecisionStatus::Pending {
                if let Some(topic) = self.topic_for(&decision.persona_id) {
                    self.enqueue_decision(&decision)?;
                    self.check_pending_route(
                        &format!("decision:{}", decision.id),
                        topic,
                        &decision.persona_id,
                        &mut mismatched,
                    )?;
                } else {
                    unmapped.insert(decision.persona_id);
                }
            }
        }
        for reminder in domain.reminders()? {
            if reminder.status != ReminderStatus::Fired {
                continue;
            }
            let Some(item) = domain.item(&reminder.item_id)? else {
                continue;
            };
            if item.is_closed() {
                continue;
            }
            if self.topic_for(&item.persona_id).is_none() {
                unmapped.insert(item.persona_id);
                continue;
            }
            let text = if reminder.fired_at.is_some_and(|at| at > reminder.due_at) {
                format!("[Late reminder] {}", reminder.message)
            } else {
                reminder.message.clone()
            };
            self.enqueue_notification(
                &format!("reminder:{}", reminder.id),
                &item.persona_id,
                &text,
            )?;
            self.check_pending_route(
                &format!("notification:reminder:{}", reminder.id),
                self.topic_for(&item.persona_id).expect("mapping checked"),
                &item.persona_id,
                &mut mismatched,
            )?;
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "DELETE FROM telegram_repairs WHERE kind IN ('unmapped_persona','route_changed')",
            [],
        )?;
        for persona in unmapped {
            tx.execute("INSERT INTO telegram_repairs(key,kind,chat,persona) VALUES(?,'unmapped_persona',?,?)", params![format!("unmapped:{persona}"), self.config.group_id, persona])?;
        }
        for (persona, old_topic) in mismatched {
            tx.execute("INSERT INTO telegram_repairs(key,kind,chat,topic,persona) VALUES(?,'route_changed',?,?,?)", params![format!("route_changed:{persona}:{old_topic}"), self.config.group_id, old_topic, persona])?;
        }
        tx.commit()?;
        if let Some((routine, day)) = due_digest {
            let body: Option<String> = self
                .db
                .query_row(
                    "SELECT body FROM digest WHERE routine=? AND day=?",
                    params![routine, day],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(body) = body {
                let excerpt = bounded_text(&body, 4000);
                let text = if excerpt.len() < body.len() {
                    format!("{excerpt}\n\n[Digest shortened; full text in the local outbox.]")
                } else {
                    excerpt
                };
                self.enqueue_notification(
                    &format!("digest:{routine}:{day}"),
                    "coordinator",
                    &text,
                )?;
            }
        }
        Ok(())
    }

    fn check_pending_route(
        &self,
        key: &str,
        topic: i64,
        persona: &str,
        mismatched: &mut std::collections::BTreeSet<(String, i64)>,
    ) -> Result<()> {
        let old: Option<i64> = self.db.query_row("SELECT topic FROM telegram_outbox WHERE key=? AND chat=? AND state='queued' AND message IS NULL", params![key,self.config.group_id], |r| r.get(0)).optional()?;
        if let Some(old) = old.filter(|old| *old != topic) {
            mismatched.insert((persona.to_owned(), old));
        }
        Ok(())
    }

    /// Oldest unconsumed instructions. Acknowledge only after the consumer commits its result;
    /// consumers must deduplicate by the returned local sequence on replay.
    pub fn instructions(&self, limit: u32) -> Result<Vec<(i64, OwnerInstruction)>> {
        let mut stmt = self.db.prepare("SELECT seq,instruction FROM telegram_inbox WHERE instruction IS NOT NULL AND consumed=0 ORDER BY seq LIMIT ?")?;
        let mut out = Vec::new();
        for row in stmt.query_map([limit], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))? {
            let (seq, raw) = row?;
            out.push((seq, serde_json::from_str(&raw)?));
        }
        Ok(out)
    }

    pub fn acknowledge_instruction(&self, sequence: i64) -> Result<()> {
        self.db.execute(
            "UPDATE telegram_inbox SET consumed=1 WHERE seq=?",
            [sequence],
        )?;
        Ok(())
    }

    fn topic_for(&self, persona: &str) -> Option<i64> {
        if persona == "coordinator" {
            Some(1)
        } else {
            self.config
                .topics
                .iter()
                .find_map(|(&topic, p)| (p == persona).then_some(topic))
        }
    }

    /// Queue a plain-text notification once per stable business key. Returns false if disabled.
    pub fn enqueue_notification(&self, key: &str, persona: &str, text: &str) -> Result<bool> {
        if self.bot.is_none() {
            return Ok(false);
        }
        let topic = self
            .topic_for(persona)
            .ok_or_else(|| anyhow::anyhow!("unmapped Telegram persona"))?;
        ensure!(
            !key.is_empty() && !text.trim().is_empty() && text.encode_utf16().count() <= 4096,
            "invalid Telegram notification"
        );
        self.db.execute(
            "INSERT OR IGNORE INTO telegram_outbox(key,owner,chat,topic,text) VALUES(?,?,?,?,?)",
            params![
                format!("notification:{key}"),
                self.config.owner_id,
                self.config.group_id,
                topic,
                text
            ],
        )?;
        Ok(true)
    }

    /// Queue a canonical decision, once, in its owning persona's topic. Unmapped personas are skipped.
    pub fn enqueue_decision(&mut self, decision: &Decision) -> Result<bool> {
        if self.bot.is_none() || decision.status != DecisionStatus::Pending {
            return Ok(false);
        }
        let Some(topic) = self.topic_for(&decision.persona_id) else {
            return Ok(false);
        };
        let key = format!("decision:{}", decision.id);
        let tx = self.db.transaction()?;
        if tx.execute("INSERT OR IGNORE INTO telegram_outbox(key,owner,chat,topic,text,decision) VALUES(?,?,?,?,?,?)",
            params![key,self.config.owner_id,self.config.group_id,topic,format!("{}\n\n{}",decision.title,decision.context),decision.id])? != 0 {
            for choice in &decision.options {
                let mut bytes = [0;16];
                getrandom::getrandom(&mut bytes).map_err(|_| anyhow::anyhow!("could not generate Telegram callback token"))?;
                let token = format!("{:032x}", u128::from_be_bytes(bytes));
                tx.execute("INSERT INTO telegram_tokens VALUES(?,?,?)", params![token,key,choice])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    fn route(&self, message: &Value) -> Option<(i64, &str)> {
        if message["chat"]["id"].as_i64() != Some(self.config.group_id)
            || message["chat"]["type"] != "supergroup"
        {
            return None;
        }
        let thread = &message["message_thread_id"];
        let topic = if thread.is_null() {
            1
        } else {
            thread.as_i64()?
        };
        if topic == 1 {
            Some((1, "coordinator"))
        } else {
            self.config.topics.get(&topic).map(|p| (topic, p.as_str()))
        }
    }

    fn is_owner(&self, user: &Value) -> bool {
        user["id"].as_i64() == Some(self.config.owner_id) && user["is_bot"] == false
    }

    fn instruction(&self, id: i64, msg: &Value) -> Option<OwnerInstruction> {
        if !self.is_owner(&msg["from"])
            || msg["date"].as_i64().is_none_or(|date| date <= 0)
            || msg
                .get("message_thread_id")
                .is_some_and(|thread| thread.as_i64().is_none_or(|id| id <= 0))
            || !msg["sender_chat"].is_null()
            || !msg["forward_origin"].is_null()
            || !msg["via_bot"].is_null()
            || msg
                .get("is_automatic_forward")
                .is_some_and(|flag| flag != false)
        {
            return None;
        }
        let (topic_id, persona_id) = self.route(msg)?;
        let text = msg["text"].as_str()?;
        if text.trim().is_empty() {
            return None;
        }
        Some(OwnerInstruction {
            update_id: id,
            owner_id: self.config.owner_id,
            chat_id: self.config.group_id,
            message_id: msg["message_id"].as_i64().filter(|id| *id > 0)?,
            topic_id,
            persona_id: persona_id.into(),
            text: text.into(),
        })
    }

    fn answer(&self, query: &Value, now: i64) -> Result<&'static str> {
        let msg = &query["message"];
        if !self.is_owner(&query["from"]) || msg["date"].as_i64().unwrap_or(0) <= 0 {
            return Ok("Not authorized");
        }
        let (Some((topic, _)), Some(message), Some(token)) = (
            self.route(msg),
            msg["message_id"].as_i64(),
            query["data"].as_str(),
        ) else {
            return Ok("Invalid button");
        };
        if token.len() != 32 {
            return Ok("Invalid button");
        }
        let binding: Option<(String, String)> = self.db.query_row(
            "SELECT o.decision,t.choice FROM telegram_tokens t JOIN telegram_outbox o ON t.key=o.key
             WHERE token=? AND o.owner=? AND o.chat=? AND o.topic=? AND o.message=?",
            params![token,self.config.owner_id,self.config.group_id,topic,message], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((id, choice)) = binding else {
            return Ok("Invalid button");
        };
        match crate::workflow::api::answer_decision_via(
            &self.path,
            &id,
            &choice,
            "telegram",
            now.saturating_mul(1000),
        ) {
            Ok(_) => Ok("Answer recorded"),
            Err(crate::workflow::WorkflowError::Domain(
                DomainError::Stale(_) | DomainError::NotFound { .. } | DomainError::Invalid(_),
            )) => Ok("Decision is no longer available"),
            Err(e) => Err(e.into()),
        }
    }

    fn rate_limit(&self, now: i64, wait: i64) -> Result<()> {
        self.db.execute(
            "UPDATE telegram_state SET retry_at=?,status='rate_limited'",
            [now.saturating_add(wait)],
        )?;
        Ok(())
    }

    async fn deliver(&mut self, now: i64) -> Result<()> {
        let Some(bot) = &self.bot else {
            return Ok(());
        };
        let retry: i64 = self
            .db
            .query_row("SELECT retry_at FROM telegram_state", [], |r| r.get(0))?;
        if now < retry {
            return Ok(());
        }
        let rows = {
            let mut query = self.db.prepare("SELECT key,chat,topic,text,decision,message,attempts FROM telegram_outbox
                WHERE state IN ('queued','sent') AND decision IS NOT NULL AND owner=?1 AND chat=?2 AND retry_at<=?3
                UNION ALL SELECT key,chat,topic,text,decision,message,attempts FROM telegram_outbox
                WHERE state='queued' AND decision IS NULL AND owner=?1 AND chat=?2 AND retry_at<=?3")?;
            query
                .query_map(
                    params![self.config.owner_id, self.config.group_id, now],
                    |r| {
                        Ok(Delivery {
                            key: r.get(0)?,
                            chat: r.get(1)?,
                            topic: r.get(2)?,
                            text: r.get(3)?,
                            decision: r.get(4)?,
                            message: r.get(5)?,
                            attempts: r.get(6)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let started = Instant::now();
        let mut budget = 4;
        for row in rows {
            if budget == 0 {
                break;
            }
            if let Some(id) = row.key.strip_prefix("notification:reminder:") {
                let domain = DomainStore::open(&self.path)?;
                let reminder = domain.reminders()?.into_iter().find(|r| r.id == id);
                let item = match reminder {
                    Some(r) if r.status == ReminderStatus::Fired => domain.item(&r.item_id)?,
                    _ => None,
                };
                match item {
                    Some(item) if item.is_closed() => {
                        self.finish(&row.key, "done", None, row.attempts, 0)?;
                        continue;
                    }
                    Some(item) if self.topic_for(&item.persona_id) == Some(row.topic) => {}
                    // Leave a definite unsent row queued until its original mapping returns.
                    // Moving it to a different topic could expose a message in the wrong place.
                    _ => continue,
                }
            }
            let mut body = json!({"chat_id":row.chat,"link_preview_options":{"is_disabled":true}});
            let mut text = if row.decision.is_some() {
                decision_text(&row.text, 4096)
            } else {
                row.text.clone()
            };
            let editing = row.message.is_some();
            if let Some(id) = &row.decision {
                let Some(decision) = DomainStore::open(&self.path)?.decision(id)? else {
                    self.finish(&row.key, "failed", row.message, row.attempts, 0)?;
                    continue;
                };
                if decision.status == DecisionStatus::Pending {
                    if editing {
                        continue;
                    }
                    if self.topic_for(&decision.persona_id) != Some(row.topic) {
                        continue;
                    }
                    let mut stmt = self.db.prepare(
                        "SELECT token,choice FROM telegram_tokens WHERE key=? ORDER BY rowid",
                    )?;
                    let buttons = stmt.query_map([&row.key], |r| {
                        let label: String = r.get(1)?;
                        Ok(json!([{"text":bounded_text(&label,64),"callback_data":r.get::<_,String>(0)?}]))
                    })?.collect::<rusqlite::Result<Vec<_>>>()?;
                    body["reply_markup"] = json!({"inline_keyboard":buttons});
                } else if editing {
                    let resolution = if decision.status == DecisionStatus::Answered {
                        format!(
                            "Answered on {}: {}",
                            decision
                                .answered_via
                                .as_deref()
                                .unwrap_or("another surface"),
                            decision.answer.as_deref().unwrap_or_default()
                        )
                    } else {
                        format!(
                            "Withdrawn: {}",
                            decision.withdrawn_reason.as_deref().unwrap_or_default()
                        )
                    };
                    let resolution = bounded_text(&resolution, 1024);
                    text = format!(
                        "{}\n\n{resolution}",
                        decision_text(&row.text, 4094 - resolution.encode_utf16().count())
                    );
                    body["reply_markup"] = json!({"inline_keyboard":[]});
                } else {
                    self.finish(&row.key, "done", None, row.attempts, 0)?;
                    continue;
                }
            }
            body["text"] = json!(text);
            let method = if let Some(message) = row.message {
                body["message_id"] = json!(message);
                "editMessageText"
            } else {
                if row.topic != 1 {
                    body["message_thread_id"] = json!(row.topic);
                }
                self.finish(&row.key, "sending", None, row.attempts, 0)?;
                "sendMessage"
            };
            budget -= 1;
            let result = bot.call(method, body, 10).await;
            let now = elapsed_since(now, started);
            match result {
                Ok(_) if editing => self.finish(&row.key, "done", row.message, 0, 0)?,
                Ok(value) => {
                    let message = value["message_id"].as_i64().filter(|id| *id > 0);
                    let state = match (message, &row.decision) {
                        (None, _) => "ambiguous",
                        (Some(_), Some(_)) => "sent",
                        (Some(_), None) => "done",
                    };
                    self.finish(&row.key, state, message, 0, 0)?;
                }
                Err(ApiError::Rate(wait)) => {
                    // Set the global hold before making the row eligible to send again.
                    self.rate_limit(now, wait)?;
                    self.finish(
                        &row.key,
                        if editing { "sent" } else { "queued" },
                        row.message,
                        row.attempts,
                        now.saturating_add(wait),
                    )?;
                    break;
                }
                Err(ApiError::Uncertain) if !editing => {
                    self.finish(&row.key, "ambiguous", None, row.attempts, 0)?
                }
                Err(error @ (ApiError::DeadChat | ApiError::DeadTopic)) => {
                    let kind = if error == ApiError::DeadChat {
                        "dead_chat"
                    } else {
                        "dead_topic"
                    };
                    let topic = (kind == "dead_topic").then_some(row.topic);
                    let key = format!("{kind}:{}:{}", row.chat, topic.unwrap_or_default());
                    let tx = self.db.transaction()?;
                    tx.execute("INSERT OR IGNORE INTO telegram_repairs(key,kind,chat,topic) VALUES(?,?,?,?)", params![key,kind,row.chat,topic])?;
                    tx.execute("INSERT OR IGNORE INTO telegram_repair_deliveries(repair_key,delivery_key) VALUES(?,?)", params![key,row.key])?;
                    tx.execute("UPDATE telegram_outbox SET state='failed',message=?,attempts=?,retry_at=0 WHERE key=?", params![row.message,row.attempts,row.key])?;
                    tx.commit()?;
                }
                Err(ApiError::Rejected) => {
                    self.finish(&row.key, "failed", row.message, row.attempts, 0)?
                }
                Err(_) => {
                    let attempts = row.attempts.saturating_add(1);
                    self.finish(
                        &row.key,
                        if editing { "sent" } else { "queued" },
                        row.message,
                        attempts,
                        now.saturating_add(5 * (1_i64 << attempts.min(7))),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn finish(
        &self,
        key: &str,
        state: &str,
        message: Option<i64>,
        attempts: u32,
        retry_at: i64,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE telegram_outbox SET state=?,message=?,attempts=?,retry_at=? WHERE key=?",
            params![state, message, attempts, retry_at, key],
        )?;
        Ok(())
    }

    async fn poll(&mut self, now: i64, timeout: u64) -> Result<()> {
        let Some(bot) = &self.bot else {
            return Ok(());
        };
        let (offset, last_poll, last_update, retry): (Option<i64>, Option<i64>, Option<i64>, i64) =
            self.db.query_row(
                "SELECT offset_id,last_poll,last_update,retry_at FROM telegram_state",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        if last_poll.is_some_and(|t| now.saturating_sub(t) > DAY) {
            self.db
                .execute("UPDATE telegram_state SET gap_at=COALESCE(gap_at,?)", [now])?;
        }
        if now < retry {
            return Ok(());
        }
        let mut request = json!({"timeout":timeout,"allowed_updates":["message","callback_query"]});
        // Telegram can pick a lower random ID after a week without updates. Drop the cursor
        // early enough to observe that rollover, after the old updates can no longer replay.
        if let Some(offset) =
            offset.filter(|_| last_update.is_none_or(|t| now.saturating_sub(t) < 6 * DAY))
        {
            request["offset"] = json!(offset);
        }
        let mut next = request["offset"].as_i64().unwrap_or(0);
        let started = Instant::now();
        let result = bot.call("getUpdates", request, timeout + 8).await;
        let now = elapsed_since(now, started);
        let batch = match result {
            Ok(value) => value,
            Err(ApiError::Rate(wait)) => return self.rate_limit(now, wait),
            Err(_) => {
                self.db.execute(
                    "UPDATE telegram_state SET status='unchecked',retry_at=?",
                    [now.saturating_add(5)],
                )?;
                return Ok(());
            }
        };
        let Some(updates) = batch.as_array() else {
            anyhow::bail!("invalid Telegram update batch");
        };
        let mut ordered = updates
            .iter()
            .map(|u| {
                let id = u["update_id"]
                    .as_i64()
                    .filter(|id| (0..i64::MAX).contains(id))
                    .ok_or_else(|| anyhow::anyhow!("invalid Telegram update ID"))?;
                Ok((id, u))
            })
            .collect::<Result<Vec<_>>>()?;
        ordered.sort_by_key(|(id, _)| *id);
        self.db
            .execute("UPDATE telegram_state SET last_poll=?", [now])?;
        for (id, update) in ordered {
            if id < next {
                continue;
            }
            let query = &update["callback_query"];
            let callback = if update.get("message").is_none() {
                query["id"].as_str().filter(|id| !id.is_empty())
            } else {
                None
            };
            let instruction = if update.get("callback_query").is_none() {
                self.instruction(id, &update["message"])
            } else {
                None
            };
            // The canonical decision transaction commits first. If interrupted here, its replay
            // is stale, never a second answer. Inbox admission and cursor advance are atomic.
            let outcome = if callback.is_some() {
                self.answer(query, now)?
            } else if instruction.is_some() {
                "instruction"
            } else {
                "rejected"
            };
            let instruction = instruction
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?;
            next = id + 1;
            {
                let tx = self.db.transaction()?;
                tx.execute("INSERT INTO telegram_inbox(update_id,received_at,outcome,instruction) VALUES(?,?,?,?)", params![id,now,outcome,instruction])?;
                tx.execute(
                    "UPDATE telegram_state SET offset_id=?,last_update=?",
                    params![next, now],
                )?;
                tx.commit()?;
            }
            if let Some(callback) = callback {
                let started = Instant::now();
                match bot
                    .call(
                        "answerCallbackQuery",
                        json!({"callback_query_id":callback,"text":outcome}),
                        3,
                    )
                    .await
                {
                    Ok(Value::Bool(true)) => {}
                    Err(ApiError::Rate(wait)) => {
                        self.rate_limit(elapsed_since(now, started), wait)?;
                        return Ok(());
                    }
                    _ => {
                        // Only the callback UI failed. Resume from the committed cursor on the
                        // next poll, including the rest of this batch; do not retry an old tap.
                        self.db.execute(
                            "UPDATE telegram_state SET status='callback_ack_failed',retry_at=0",
                            [],
                        )?;
                        return Ok(());
                    }
                }
            }
        }
        self.db
            .execute("UPDATE telegram_state SET status='ok',retry_at=0", [])?;
        Ok(())
    }

    /// Do a bounded delivery pass, then one long poll (25 seconds maximum). Call serially.
    /// `now` is UTC, injected so recovery and rate limiting can be exercised locally.
    pub async fn step(&mut self, now: OffsetDateTime, timeout_secs: u64) -> Result<()> {
        let now = now.unix_timestamp();
        if self.bot.is_none() {
            return Ok(());
        }
        let started = Instant::now();
        self.deliver(now).await?;
        self.poll(elapsed_since(now, started), timeout_secs.min(25))
            .await
    }

    /// Receive available updates without delivering queued notifications first.
    pub async fn poll_updates(&mut self, now: OffsetDateTime) -> Result<()> {
        if self.bot.is_some() {
            // Advance through a bounded number of Telegram pages before delivering. If the
            // source remains busy, fail the pass rather than send past unread owner updates.
            for _ in 0..100 {
                let before: Option<i64> =
                    self.db
                        .query_row("SELECT offset_id FROM telegram_state", [], |r| r.get(0))?;
                self.poll(now.unix_timestamp(), 0).await?;
                let health = self.health()?;
                ensure!(
                    health.status == "ok" && health.retry_at <= now.unix_timestamp(),
                    "Telegram input could not be checked"
                );
                let after: Option<i64> =
                    self.db
                        .query_row("SELECT offset_id FROM telegram_state", [], |r| r.get(0))?;
                if after == before {
                    return Ok(());
                }
            }
            anyhow::bail!("Telegram update backlog exceeds one input pass");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
