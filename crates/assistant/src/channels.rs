//! Read-only projections of channel state, without message contents or credentials.

use std::path::Path;

use anyhow::Result;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};

use crate::gateway::telegram::TelegramConfig;

fn table(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )
}

/// Return configured routes, health, and at most 100 recorded delivery intents.
pub fn telegram(path: &Path, config: Option<&TelegramConfig>, enabled: bool) -> Result<Value> {
    let mut health = json!({"status":if enabled { "unchecked" } else { "disabled" }, "error":null,
        "last_poll_at":null, "gap_at":null, "retry_at":null, "poll_scope":"unattributed",
        "ambiguous_sends":null, "failed_deliveries":null, "repair_needed":[], "unattributed_repairs_omitted":true});
    let mut routes = Vec::new();
    if let Some(config) = config {
        routes.push(json!({"topic_id":1,"persona_id":"coordinator"}));
        routes.extend(
            config
                .topics
                .iter()
                .map(|(topic, persona)| json!({"topic_id":topic,"persona_id":persona})),
        );
    }
    let mut history = Vec::new();
    if path.try_exists()? {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        if table(&db, "telegram_state")? {
            let state: Option<(String, Option<i64>, Option<i64>, i64)> = db
                .query_row(
                    "SELECT status,last_poll,gap_at,retry_at FROM telegram_state WHERE singleton=1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            if let Some((status, poll, gap, retry)) = state {
                if enabled {
                    health["status"] = json!(match status.as_str() {
                        "ok" => "ok",
                        "rate_limited" => "rate_limited",
                        _ => "unchecked",
                    });
                    if status == "callback_ack_failed" {
                        health["error"] = json!(
                            "Telegram callback acknowledgement failed; check the decision's current state."
                        );
                    }
                }
                health["last_poll_at"] = json!(poll);
                health["gap_at"] = json!(gap);
                health["retry_at"] = json!(retry);
            }
        }
        if let (Some(config), true) = (config, table(&db, "telegram_outbox")?) {
            let (ambiguous, failed): (i64, i64) = db.query_row(
                "SELECT count(*) FILTER(WHERE state='ambiguous'), count(*) FILTER(WHERE state='failed') FROM telegram_outbox WHERE owner=? AND chat=?",
                params![config.owner_id, config.group_id], |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            health["ambiguous_sends"] = json!(ambiguous);
            health["failed_deliveries"] = json!(failed);
            if table(&db, "telegram_repairs")? && table(&db, "telegram_repair_deliveries")? {
                let mut stmt = db.prepare("SELECT DISTINCT r.kind,r.topic,r.persona FROM telegram_repairs r JOIN telegram_repair_deliveries rd ON rd.repair_key=r.key JOIN telegram_outbox o ON o.key=rd.delivery_key WHERE r.chat=?1 AND o.chat=?1 AND o.owner=?2 ORDER BY r.kind,r.topic,r.persona")?;
                let repairs = stmt.query_map(params![config.group_id, config.owner_id], |r| Ok(json!({"kind":r.get::<_, String>(0)?,"topic_id":r.get::<_, Option<i64>>(1)?,"persona_id":r.get::<_, Option<String>>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                health["repair_needed"] = json!(repairs);
            }
            let domain = table(&db, "assistant_domain_entities")?;
            let sql = if domain {
                "SELECT o.rowid,o.topic,o.state,o.decision,o.message,o.key,d.body,i.body FROM telegram_outbox o LEFT JOIN assistant_domain_entities d ON d.kind='decision' AND d.id=o.decision LEFT JOIN assistant_domain_entities r ON r.kind='reminder' AND r.id=substr(o.key,23) AND o.key LIKE 'notification:reminder:%' LEFT JOIN assistant_domain_entities i ON i.kind='item' AND i.id=r.parent_id WHERE o.owner=? AND o.chat=? ORDER BY o.rowid DESC LIMIT 100"
            } else {
                "SELECT rowid,topic,state,decision,message,key,NULL,NULL FROM telegram_outbox WHERE owner=? AND chat=? ORDER BY rowid DESC LIMIT 100"
            };
            let mut stmt = db.prepare(sql)?;
            let rows = stmt.query_map(params![config.owner_id, config.group_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?;
            for row in rows {
                let (id, topic, state, decision, message, key, body, item) = row?;
                let canonical = body
                    .as_deref()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?;
                let reminder_item = item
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
                let persona = canonical
                    .as_ref()
                    .and_then(|v| v["persona_id"].as_str())
                    .or_else(|| {
                        reminder_item
                            .as_ref()
                            .and_then(|v| v["persona_id"].as_str())
                    })
                    .or_else(|| {
                        key.starts_with("notification:digest:")
                            .then_some("coordinator")
                    });
                let state = match state.as_str() {
                    "queued" | "sending" | "sent" | "failed" | "ambiguous" | "done" => {
                        state.as_str()
                    }
                    _ => "unknown",
                };
                let outcome = if state == "done" {
                    if message.is_some() {
                        Some("sent")
                    } else {
                        Some("retired")
                    }
                } else {
                    None
                };
                history.push(json!({"id":id,"topic_id":topic,"delivery_state":state,"done_outcome":outcome,"kind":if decision.is_some() {"decision"} else {"notification"},"decision_status":status,"answered_via":via,"persona_id":persona,"recorded_at":null}));
            }
        }
    }
    Ok(json!({"enabled":enabled,"health":health,"routes":routes,"history":history}))
}
