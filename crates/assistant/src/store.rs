//! The assistant's work store: a SQLite database in its data directory, apart from the
//! conversation history, holding what must survive a restart: admitted mail and its analysed
//! facts, each source's cursor and health, and the daily digests with their delivery state.
//!
//! Admission is one transaction: the new mail, the advanced cursor and the source's health are
//! written together, so a crash leaves either all of it or none, and re-reading a source after
//! a lost cursor admits nothing twice (the source and message id are the key). A digest is keyed
//! by routine and local day, so a day gets at most one.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::facts::MailFacts;
use crate::mailbox::Mail;

/// The work store, in the data directory.
pub const WORK_DB: &str = "work.db";

/// Analyses tried on one mail before it is reported as unreadable.
pub const MAX_ATTEMPTS: i64 = 3;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS mail (
    source TEXT NOT NULL,
    message_id TEXT NOT NULL,
    received_at TEXT NOT NULL,
    sender TEXT NOT NULL,
    subject TEXT NOT NULL,
    body TEXT NOT NULL,
    admitted_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'processed', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    category TEXT,
    summary TEXT,
    action_needed INTEGER,
    due TEXT,
    session_id TEXT,
    processed_at TEXT,
    digest_day TEXT,
    PRIMARY KEY (source, message_id)
);
CREATE TABLE IF NOT EXISTS cursor (
    source TEXT PRIMARY KEY,
    position TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mail_departure (
    source TEXT NOT NULL,
    message_id TEXT NOT NULL,
    PRIMARY KEY (source, message_id)
);
CREATE TABLE IF NOT EXISTS workflow_mail (
    workflow_id TEXT NOT NULL,
    source TEXT NOT NULL,
    message_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'done', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    PRIMARY KEY (workflow_id, source, message_id)
);
CREATE TABLE IF NOT EXISTS workflow_mail_order (
    workflow_id TEXT NOT NULL, source TEXT NOT NULL, message_id TEXT NOT NULL,
    sequence INTEGER NOT NULL, PRIMARY KEY (workflow_id, source, message_id)
);
CREATE TABLE IF NOT EXISTS workflow_mail_sequence (id INTEGER PRIMARY KEY CHECK(id = 1), value INTEGER NOT NULL);
INSERT OR IGNORE INTO workflow_mail_sequence(id, value) VALUES (1, 0);
CREATE TABLE IF NOT EXISTS mail_baseline (
    source TEXT NOT NULL,
    scope TEXT NOT NULL,
    boundary TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    older_count INTEGER NOT NULL CHECK (older_count >= 0),
    PRIMARY KEY (source, scope)
);
CREATE TABLE IF NOT EXISTS source_health (
    source TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('ok', 'unchecked')),
    checked_at TEXT NOT NULL,
    last_ok_at TEXT,
    error TEXT
);
CREATE TABLE IF NOT EXISTS digest (
    routine TEXT NOT NULL,
    day TEXT NOT NULL,
    composed_at TEXT NOT NULL,
    body TEXT NOT NULL,
    delivered_at TEXT,
    delivery_ref TEXT,
    PRIMARY KEY (routine, day)
);
";

#[derive(Debug, thiserror::Error)]
#[error("work store: {0}")]
pub struct StoreError(#[from] rusqlite::Error);

fn stamp(at: OffsetDateTime) -> String {
    at.to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// A mail waiting for its analysis.
#[derive(Debug, Clone)]
pub struct Pending {
    pub source: String,
    pub mail: Mail,
}

/// A source's last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    pub ok: bool,
    pub checked_at: String,
    pub last_ok_at: Option<String>,
    pub error: Option<String>,
}

/// A mail line of a digest.
#[derive(Debug, Clone)]
pub struct DigestLine {
    pub subject: String,
    pub sender: String,
    /// `None` when the analysis failed [`MAX_ATTEMPTS`] times.
    pub facts: Option<(String, String, bool, Option<String>)>,
}

/// A digest not yet delivered.
#[derive(Debug, Clone)]
pub struct Undelivered {
    pub routine: String,
    pub day: String,
    pub body: String,
}

pub struct WorkStore {
    conn: Connection,
}

impl WorkStore {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(SCHEMA)?;
        // All writers of this database share the domain event and activity tables.
        crate::domain::DomainStore::open(path).map_err(|error| match error {
            crate::domain::Error::Database(error) => StoreError(error),
            other => StoreError(rusqlite::Error::ToSqlConversionFailure(Box::new(other))),
        })?;
        backfill_digest_activities(&mut conn)?;
        Ok(Self { conn })
    }

    pub fn cursor(&self, source: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT position FROM cursor WHERE source = ?1",
                [source],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Admits `mails` read from `source`, advances its cursor and records it as checked, in one
    /// transaction. Returns how many were new.
    pub fn admit(
        &mut self,
        source: &str,
        mails: &[Mail],
        now: OffsetDateTime,
    ) -> Result<usize, StoreError> {
        self.admit_with_window(source, mails, now, None)
    }

    pub fn admit_with_window(
        &mut self,
        source: &str,
        mails: &[Mail],
        now: OffsetDateTime,
        window: Option<(&str, crate::mail::Baseline)>,
    ) -> Result<usize, StoreError> {
        let end = now;
        let now = stamp(now);
        let tx = self.conn.transaction()?;
        if let Some((prefix, baseline)) = window {
            tx.execute("INSERT INTO mail_baseline (source, scope, boundary, checked_at, older_count)
                VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (source, scope) DO UPDATE SET
                boundary = excluded.boundary, checked_at = excluded.checked_at, older_count = excluded.older_count",
                params![source, prefix, stamp(baseline.start), stamp(baseline.checked_at), i64::try_from(baseline.older_count).map_err(|_| rusqlite::Error::InvalidQuery)?])?;
            // Mark the previous window membership departed, then restore every observed ID.
            // Julian-day comparison avoids textual ordering differences between RFC3339 fractions.
            tx.execute(
                "INSERT OR IGNORE INTO mail_departure SELECT source, message_id FROM mail
                WHERE source = ?1 AND substr(message_id, 1, length(?2)) = ?2
                AND julianday(received_at) BETWEEN julianday(?3) AND julianday(?4)",
                params![source, prefix, stamp(baseline.start), stamp(end)],
            )?;
            for mail in mails {
                tx.execute(
                    "DELETE FROM mail_departure WHERE source = ?1 AND message_id = ?2",
                    params![source, mail.message_id],
                )?;
            }
        }
        let mut admitted = 0;
        for mail in mails {
            admitted += tx.execute(
                "INSERT OR IGNORE INTO mail
                 (source, message_id, received_at, sender, subject, body, admitted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    source,
                    mail.message_id,
                    stamp(mail.received_at),
                    mail.sender,
                    mail.subject,
                    mail.body,
                    now
                ],
            )?;
        }
        if let Some(last) = mails.iter().map(Mail::position).max() {
            // Never move a cursor backwards, whatever order a re-read returns.
            tx.execute(
                "INSERT INTO cursor (source, position, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (source) DO UPDATE SET position = excluded.position,
                     updated_at = excluded.updated_at
                 WHERE excluded.position > cursor.position",
                params![source, last, now],
            )?;
        }
        tx.execute(
            "INSERT INTO source_health (source, status, checked_at, last_ok_at, error)
             VALUES (?1, 'ok', ?2, ?2, NULL)
             ON CONFLICT (source) DO UPDATE SET status = 'ok', checked_at = ?2,
                 last_ok_at = ?2, error = NULL",
            params![source, now],
        )?;
        record_domain_event(
            &tx,
            "source.changed",
            source,
            now.as_str(),
            json!({"source":source}),
        )?;
        tx.commit()?;
        Ok(admitted)
    }

    /// Records that `source` could not be read: it is unchecked, not empty.
    pub fn source_failed(
        &self,
        source: &str,
        error: &str,
        now: OffsetDateTime,
    ) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO source_health (source, status, checked_at, last_ok_at, error)
             VALUES (?1, 'unchecked', ?2, NULL, ?3)
             ON CONFLICT (source) DO UPDATE SET status = 'unchecked', checked_at = ?2,
                 error = ?3",
            params![source, stamp(now), error],
        )?;
        record_domain_event(
            &tx,
            "source.changed",
            source,
            &stamp(now),
            json!({"source":source}),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn health(&self, source: &str) -> Result<Option<Health>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT status, checked_at, last_ok_at, error FROM source_health WHERE source = ?1",
                [source],
                |r| {
                    Ok(Health {
                        ok: r.get::<_, String>(0)? == "ok",
                        checked_at: r.get(1)?,
                        last_ok_at: r.get(2)?,
                        error: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn scoped_mail_dates(
        &self,
        source: &str,
        prefix: &str,
    ) -> Result<Vec<OffsetDateTime>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT received_at FROM mail m WHERE source = ?1 AND substr(message_id, 1, length(?2)) = ?2 AND NOT EXISTS (SELECT 1 FROM mail_departure d WHERE d.source = m.source AND d.message_id = m.message_id)")?;
        let dates = stmt.query_map(params![source, prefix], |row| {
            let value: String = row.get(0)?;
            OffsetDateTime::parse(&value, &Rfc3339).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })?;
        Ok(dates.collect::<Result<_, _>>()?)
    }

    pub fn mail_baseline(
        &self,
        source: &str,
        scope: &str,
    ) -> Result<Option<crate::mail::Baseline>, StoreError> {
        Ok(self.conn.query_row("SELECT boundary, checked_at, older_count FROM mail_baseline WHERE source = ?1 AND scope = ?2",
            params![source, scope], |row| {
                let parse = |column| {
                    let value: String = row.get(column)?;
                    OffsetDateTime::parse(&value, &Rfc3339).map_err(|error| rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error)))
                };
                let count = row.get::<_, i64>(2)?;
                let older_count = usize::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(2, count))?;
                Ok(crate::mail::Baseline { start: parse(0)?, checked_at: parse(1)?, older_count })
            }).optional()?)
    }

    /// Mail still to analyse, oldest first.
    pub fn pending(&self) -> Result<Vec<Pending>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT source, message_id, received_at, sender, subject, body FROM mail
             WHERE status = 'new' ORDER BY received_at, message_id",
        )?;
        let rows = statement.query_map([], |r| {
            let received: String = r.get(2)?;
            Ok(Pending {
                source: r.get(0)?,
                mail: Mail {
                    message_id: r.get(1)?,
                    received_at: OffsetDateTime::parse(&received, &Rfc3339)
                        .unwrap_or(OffsetDateTime::UNIX_EPOCH),
                    sender: r.get(3)?,
                    subject: r.get(4)?,
                    body: r.get(5)?,
                },
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// All admitted mail, independently of digest status, in bounded batches.
    pub(crate) fn workflow_pending(
        &self,
        workflow_id: &str,
        limit: usize,
    ) -> Result<Vec<Pending>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT m.source, m.message_id, m.received_at, m.sender, m.subject, m.body
             FROM mail m LEFT JOIN workflow_mail w ON w.workflow_id = ?1
                AND w.source = m.source AND w.message_id = m.message_id
             WHERE w.status IS NULL OR w.status = 'pending' OR EXISTS (
                 SELECT 1 FROM assistant_domain_entities o WHERE o.kind = 'workflow_observation'
                 AND json_extract(o.body, '$.workflow_id') = ?1
                 AND json_extract(o.body, '$.source') = m.source
                 AND json_extract(o.body, '$.message_id') = m.message_id
                 AND json_extract(o.body, '$.outcome.outcome') = 'unchecked') OR (w.status = 'failed' AND EXISTS (
                 SELECT 1 FROM assistant_domain_entities o WHERE o.kind = 'workflow_observation'
                 AND json_extract(o.body, '$.workflow_id') = ?1
                 AND json_extract(o.body, '$.source') = m.source
                 AND json_extract(o.body, '$.message_id') = m.message_id
                 AND json_extract(o.body, '$.outcome.outcome') != 'blocked'))
             ORDER BY COALESCE((SELECT sequence FROM workflow_mail_order o WHERE o.workflow_id = ?1 AND o.source = m.source AND o.message_id = m.message_id), 0), m.received_at, m.source, m.message_id LIMIT ?2",
        )?;
        let rows = statement.query_map(
            params![workflow_id, i64::try_from(limit).unwrap_or(i64::MAX)],
            |r| {
                let received: String = r.get(2)?;
                let received_at = OffsetDateTime::parse(&received, &Rfc3339).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        2,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
                Ok(Pending {
                    source: r.get(0)?,
                    mail: Mail {
                        message_id: r.get(1)?,
                        received_at,
                        sender: r.get(3)?,
                        subject: r.get(4)?,
                        body: r.get(5)?,
                    },
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn workflow_result(
        &self,
        workflow: &str,
        pending: &Pending,
        result: WorkflowMailResult,
    ) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE workflow_mail_sequence SET value = value + 1 WHERE id = 1",
            [],
        )?;
        let mail = crate::workflow::UntrustedMail::from_mail(&pending.source, &pending.mail);
        let key = crate::workflow::runtime::observation_key(workflow, &mail);
        let observed: Option<String> = tx.query_row("SELECT body FROM assistant_domain_entities WHERE kind = 'workflow_observation' AND id = ?1", [&key], |r| r.get(0)).optional()?;
        let result = if let Some(body) = observed {
            let value: serde_json::Value = serde_json::from_str(&body).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?;
            if value
                .pointer("/outcome/outcome")
                .and_then(serde_json::Value::as_str)
                == Some("blocked")
            {
                WorkflowMailResult::Blocked
            } else {
                WorkflowMailResult::Done
            }
        } else {
            // Completion is justified only by a committed observation. A concurrent legacy
            // retry may have removed the observation after another worker read it.
            if matches!(result, WorkflowMailResult::Done) {
                WorkflowMailResult::Unavailable
            } else {
                result
            }
        };
        let (status, attempts, error) = match result {
            WorkflowMailResult::Done => ("done", 0, None),
            WorkflowMailResult::Blocked => ("failed", 0, Some("workflow refused the observation")),
            WorkflowMailResult::Invalid => ("pending", 1, Some("invalid extraction")),
            WorkflowMailResult::Unavailable => ("pending", 0, Some("local extraction unavailable")),
            WorkflowMailResult::DecisionUnavailable => (
                "pending",
                0,
                Some("instinct decision unavailable; unchecked"),
            ),
        };
        tx.execute(
            "INSERT INTO workflow_mail (workflow_id, source, message_id, status, attempts, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (workflow_id, source, message_id) DO UPDATE SET
                 status = CASE WHEN excluded.status = 'pending' AND workflow_mail.status = 'done' THEN 'pending'
                     WHEN excluded.status = 'done' THEN 'done'
                    WHEN workflow_mail.status != 'pending' THEN workflow_mail.status
                    WHEN excluded.status = 'failed' THEN 'failed'
                    WHEN workflow_mail.attempts + excluded.attempts >= ?7 THEN 'failed' ELSE 'pending' END,
                attempts = CASE WHEN workflow_mail.status = 'pending' THEN workflow_mail.attempts + excluded.attempts ELSE workflow_mail.attempts END,
                last_error = CASE WHEN excluded.status = 'done' THEN NULL WHEN workflow_mail.status = 'pending' THEN excluded.last_error ELSE workflow_mail.last_error END",
            params![workflow, pending.source, pending.mail.message_id, status, attempts, error, MAX_ATTEMPTS],
        )?;
        tx.execute("INSERT INTO workflow_mail_order(workflow_id, source, message_id, sequence) VALUES (?1, ?2, ?3, (SELECT value FROM workflow_mail_sequence WHERE id = 1)) ON CONFLICT(workflow_id, source, message_id) DO UPDATE SET sequence = excluded.sequence", params![workflow, pending.source, pending.mail.message_id])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn workflow_last_attempt(&self, workflow: &str) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM workflow_mail_order WHERE workflow_id = ?1",
            [workflow],
            |r| r.get(0),
        )?)
    }

    pub fn processed(
        &self,
        source: &str,
        message_id: &str,
        facts: &MailFacts,
        session_id: &str,
        now: OffsetDateTime,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE mail SET status = 'processed', attempts = attempts + 1, last_error = NULL,
                 category = ?3, summary = ?4, action_needed = ?5, due = ?6, session_id = ?7,
                 processed_at = ?8
             WHERE source = ?1 AND message_id = ?2 AND status = 'new'",
            params![
                source,
                message_id,
                facts.category.as_str(),
                facts.summary,
                facts.action_needed,
                facts.due.map(|d| d.to_string()),
                session_id,
                stamp(now)
            ],
        )?;
        Ok(())
    }

    /// Records a failed analysis; the mail is given up after [`MAX_ATTEMPTS`].
    pub fn attempt_failed(
        &self,
        source: &str,
        message_id: &str,
        error: &str,
    ) -> Result<bool, StoreError> {
        self.conn.execute(
            "UPDATE mail SET attempts = attempts + 1, last_error = ?3,
                 status = CASE WHEN attempts + 1 >= ?4 THEN 'failed' ELSE 'new' END
             WHERE source = ?1 AND message_id = ?2 AND status = 'new'",
            params![source, message_id, error, MAX_ATTEMPTS],
        )?;
        let status: String = self.conn.query_row(
            "SELECT status FROM mail WHERE source = ?1 AND message_id = ?2",
            params![source, message_id],
            |r| r.get(0),
        )?;
        Ok(status == "failed")
    }

    /// Records an error that does not count as an attempt (the model could not be reached).
    pub fn note_error(
        &self,
        source: &str,
        message_id: &str,
        error: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE mail SET last_error = ?3 WHERE source = ?1 AND message_id = ?2",
            params![source, message_id, error],
        )?;
        Ok(())
    }

    /// Composes the digest of `day` once: `compose` receives the analysed mail not yet in any
    /// digest and the count still being analysed, and its text is stored with those mails
    /// marked as digested, in one transaction. Returns `false` when the day already has one.
    pub fn compose_digest(
        &mut self,
        routine: &str,
        day: &str,
        now: OffsetDateTime,
        compose: impl FnOnce(&[DigestLine], usize) -> String,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let exists = tx
            .query_row(
                "SELECT 1 FROM digest WHERE routine = ?1 AND day = ?2",
                params![routine, day],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if exists {
            return Ok(false);
        }
        let lines = {
            let mut statement = tx.prepare(
                "SELECT subject, sender, status, category, summary, action_needed, due FROM mail
                 WHERE digest_day IS NULL AND status IN ('processed', 'failed')
                 ORDER BY received_at, message_id",
            )?;
            statement
                .query_map([], |r| {
                    let processed = r.get::<_, String>(2)? == "processed";
                    Ok(DigestLine {
                        subject: r.get(0)?,
                        sender: r.get(1)?,
                        facts: if processed {
                            Some((r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                        } else {
                            None
                        },
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        let waiting: i64 =
            tx.query_row("SELECT COUNT(*) FROM mail WHERE status = 'new'", [], |r| {
                r.get(0)
            })?;
        let body = compose(&lines, usize::try_from(waiting).unwrap_or(0));
        tx.execute(
            "UPDATE mail SET digest_day = ?1
             WHERE digest_day IS NULL AND status IN ('processed', 'failed')",
            [day],
        )?;
        tx.execute(
            "INSERT INTO digest (routine, day, composed_at, body) VALUES (?1, ?2, ?3, ?4)",
            params![routine, day, stamp(now), body],
        )?;
        let at = stamp(now);
        let id = format!("digest:{routine}:{day}");
        let activity = json!({"id": id, "item_id": null, "persona_id": null,
            "description": format!("Daily digest composed for {day}"), "routine": true,
            "at": timestamp_millis(now)});
        if tx.execute("INSERT OR IGNORE INTO assistant_domain_entities(kind,id,parent_id,body) VALUES ('activity',?1,NULL,?2)", params![id, activity.to_string()])? != 0 {
            record_domain_event(&tx, "activity.created", &id, &at, activity)?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn undelivered(&self) -> Result<Vec<Undelivered>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT routine, day, body FROM digest WHERE delivered_at IS NULL ORDER BY day",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Undelivered {
                routine: r.get(0)?,
                day: r.get(1)?,
                body: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delivered(
        &self,
        routine: &str,
        day: &str,
        reference: &str,
        now: OffsetDateTime,
    ) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE digest SET delivered_at = ?3, delivery_ref = ?4
             WHERE routine = ?1 AND day = ?2 AND delivered_at IS NULL",
            params![routine, day, stamp(now), reference],
        )?;
        if changed != 0 {
            let id = format!("digest-delivered:{routine}:{day}");
            let activity = json!({"id": id, "item_id": null, "persona_id": null,
                "description": format!("Daily digest delivered for {day}"), "routine": true,
                "at": timestamp_millis(now)});
            if tx.execute("INSERT OR IGNORE INTO assistant_domain_entities(kind,id,parent_id,body) VALUES ('activity',?1,NULL,?2)", params![id, activity.to_string()])? != 0 {
                record_domain_event(&tx, "activity.created", &id, &stamp(now), activity)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Everything the store holds, for `assistant status`.
    pub fn report(&self) -> Result<Value, StoreError> {
        let mut sources = Vec::new();
        {
            let mut statement = self.conn.prepare(
                "SELECT h.source, h.status, h.checked_at, h.last_ok_at, h.error, c.position
                 FROM source_health h LEFT JOIN cursor c ON c.source = h.source
                 ORDER BY h.source",
            )?;
            let rows = statement.query_map([], |r| {
                Ok(json!({
                    "source": r.get::<_, String>(0)?,
                    "status": r.get::<_, String>(1)?,
                    "checked_at": r.get::<_, String>(2)?,
                    "last_ok_at": r.get::<_, Option<String>>(3)?,
                    "error": r.get::<_, Option<String>>(4)?,
                    "cursor": r.get::<_, Option<String>>(5)?,
                }))
            })?;
            for row in rows {
                sources.push(row?);
            }
        }
        let mut mail = serde_json::Map::new();
        {
            let mut statement = self
                .conn
                .prepare("SELECT status, COUNT(*) FROM mail GROUP BY status")?;
            let rows =
                statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (status, count) = row?;
                mail.insert(status, count.into());
            }
        }
        let mut digests = Vec::new();
        {
            let mut statement = self.conn.prepare(
                "SELECT routine, day, composed_at, delivered_at, delivery_ref FROM digest
                 ORDER BY day",
            )?;
            let rows = statement.query_map([], |r| {
                Ok(json!({
                    "routine": r.get::<_, String>(0)?,
                    "day": r.get::<_, String>(1)?,
                    "composed_at": r.get::<_, String>(2)?,
                    "delivered_at": r.get::<_, Option<String>>(3)?,
                    "delivery_ref": r.get::<_, Option<String>>(4)?,
                }))
            })?;
            for row in rows {
                digests.push(row?);
            }
        }
        let workflow_mail = {
            let mut statement = self.conn.prepare("SELECT workflow_id, status, COUNT(*) FROM workflow_mail GROUP BY workflow_id, status ORDER BY workflow_id, status")?;
            let rows = statement.query_map([], |r| Ok(json!({"workflow_id":r.get::<_, String>(0)?, "status":r.get::<_, String>(1)?, "count":r.get::<_, i64>(2)?})))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let workflow_failures = {
            let mut statement = self.conn.prepare("SELECT workflow_id, source, message_id, status, attempts, last_error FROM workflow_mail WHERE last_error IS NOT NULL ORDER BY workflow_id, source, message_id LIMIT 100")?;
            let rows = statement.query_map([], |r| Ok(json!({"workflow_id":r.get::<_, String>(0)?, "source":r.get::<_, String>(1)?, "message_id":r.get::<_, String>(2)?, "status":r.get::<_, String>(3)?, "attempts":r.get::<_, i64>(4)?, "error":r.get::<_, String>(5)?})))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        Ok(
            json!({"sources": sources, "mail": mail, "digests": digests, "workflow_mail": workflow_mail, "workflow_failures": workflow_failures}),
        )
    }
}

pub(crate) enum WorkflowMailResult {
    Done,
    Blocked,
    Invalid,
    Unavailable,
    DecisionUnavailable,
}

fn timestamp_millis(at: OffsetDateTime) -> i64 {
    i64::try_from(at.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

fn backfill_digest_activities(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    let rows = {
        let mut statement =
            tx.prepare("SELECT routine,day,composed_at,delivered_at FROM digest")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (routine, day, composed, delivered) in rows {
        for (prefix, verb, timestamp) in [
            ("digest", "composed", Some(composed)),
            ("digest-delivered", "delivered", delivered),
        ] {
            let Some(timestamp) = timestamp else { continue };
            let parsed = OffsetDateTime::parse(&timestamp, &Rfc3339)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            let id = format!("{prefix}:{routine}:{day}");
            let activity = json!({"id": id, "item_id": null, "persona_id": null,
                "description": format!("Daily digest {verb} for {day}"), "routine": true,
                "at": timestamp_millis(parsed)});
            if tx.execute("INSERT OR IGNORE INTO assistant_domain_entities(kind,id,parent_id,body) VALUES ('activity',?1,NULL,?2)", params![id, activity.to_string()])? != 0 {
                record_domain_event(&tx, "activity.created", &id, &timestamp, activity)?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

fn record_domain_event(
    tx: &rusqlite::Transaction<'_>,
    kind: &str,
    id: &str,
    at: &str,
    data: Value,
) -> Result<(), StoreError> {
    let parsed = OffsetDateTime::parse(at, &Rfc3339)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    tx.execute(
        "INSERT INTO assistant_domain_events(kind,entity_id,at,data) VALUES (?1,?2,?3,?4)",
        params![kind, id, timestamp_millis(parsed), data.to_string()],
    )?;
    Ok(())
}
