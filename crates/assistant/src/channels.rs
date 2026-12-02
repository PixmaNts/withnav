//! Read-only projections of channel state, without message contents or credentials.

use std::path::Path;

use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

use crate::gateway::telegram::{TelegramConfig, TelegramHealth};

/// Return the configured routes, health, and at most 100 recorded delivery intents.
pub fn telegram(path: &Path, config: Option<&TelegramConfig>, enabled: bool) -> Result<Value> {
    let health = TelegramHealth::read(path, enabled)?;
    let routes: Vec<_> = config
        .into_iter()
        .flat_map(|c| &c.topics)
        .map(|(topic, persona)| json!({"topic_id":topic,"persona_id":persona}))
        .collect();
    let mut history = Vec::new();
    if path.try_exists()? {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='telegram_outbox')", [], |r| r.get(0))?;
        if exists {
            let domain: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='assistant_domain_entities')", [], |r| r.get(0))?;
            let sql = if domain {
                "SELECT o.rowid,o.topic,o.state,o.decision,d.body FROM telegram_outbox o LEFT JOIN assistant_domain_entities d ON d.kind='decision' AND d.id=o.decision ORDER BY o.rowid DESC LIMIT 100"
            } else {
                "SELECT rowid,topic,state,decision,NULL FROM telegram_outbox ORDER BY rowid DESC LIMIT 100"
            };
            let mut stmt = db.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            for row in rows {
                let (id, topic, state, decision, body) = row?;
                let canonical = body
                    .as_deref()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?;
                let status = canonical
                    .as_ref()
                    .and_then(|v| v["status"].as_str())
                    .filter(|s| matches!(*s, "pending" | "answered" | "withdrawn"));
                let via = canonical
                    .as_ref()
                    .and_then(|v| v["answered_via"].as_str())
                    .filter(|s| matches!(*s, "web" | "telegram"));
                let persona = canonical.as_ref().and_then(|v| v["persona_id"].as_str());
                let state = match state.as_str() {
                    "queued" | "sending" | "sent" | "failed" | "ambiguous" => state.as_str(),
                    _ => "unknown",
                };
                history.push(json!({"id":id,"topic_id":topic,"delivery_state":state,"decision_id":decision,"decision_status":status,"answered_via":via,"persona_id":persona,"recorded_at":null}));
            }
        }
    }
    Ok(json!({"enabled":enabled,"health":health,"routes":routes,"history":history}))
}
