//! What every trigger shares once it decided that something starts a workflow: the event, stored
//! with its runs in the transaction that decided it.
#![allow(clippy::disallowed_macros)]

use bosco_core::canonical;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use super::abort;

/// Something that happened, raised by Bosco itself: it happens once under `id` in its `source`.
#[derive(Clone, Debug)]
pub(crate) struct Event {
    pub(crate) source: String,
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) kind_version: i64,
    /// RFC 3339.
    pub(crate) occurred: String,
    pub(crate) payload: Value,
}

impl Event {
    /// Tells a note sent again from another one under the same reference, even once the retention
    /// purge erased the payload.
    fn digest(&self) -> rusqlite::Result<String> {
        let canonical =
            canonical::encode(&self.payload).map_err(|error| abort(error.to_string()))?;
        Ok(hex::encode(canonical.sha256))
    }
}

/// The admission that stored `event`'s id, if one did, and whether its payload was the same.
pub(crate) fn already_stored(
    tx: &Transaction<'_>,
    event: &Event,
) -> rusqlite::Result<Option<(i64, bool)>> {
    let stored: Option<(i64, String)> = tx
        .query_row(
            "SELECT admission_id,content_hash FROM event WHERE source_id=?1 AND event_id=?2",
            [&event.source, &event.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    stored
        .map(|(id, hash)| Ok((id, hash == event.digest()?)))
        .transpose()
}

/// Stores `event` alone; its admission id, which also places its runs in the order of all runs.
fn store_event(tx: &Transaction<'_>, event: &Event, now: i64) -> rusqlite::Result<i64> {
    let last: Option<i64> = tx
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='event'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let id = last.unwrap_or(0) + 1;
    tx.execute(
        "INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload)
         VALUES (?1,?2,?3,?4,?5,'external',?6,?7,?1,?8,?9)",
        params![id, event.source, event.id, event.kind, event.kind_version, event.occurred, now, event.digest()?, event.payload.to_string()],
    )?;
    Ok(id)
}

/// Queues the run of `workflow`'s `version` for the stored event `admission`, or holds it when
/// the workflow cannot run now.
fn store_run(
    tx: &Transaction<'_>,
    admission: i64,
    workflow: &str,
    version: Option<i64>,
) -> rusqlite::Result<()> {
    let allowance = version
        .map(|_| pinned_allowance_ms(tx, workflow))
        .transpose()?;
    let state = if version.is_some() { "queued" } else { "held" };
    tx.execute(
        "INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
         VALUES (?1,?2,?3,?4,?5,?2,?6)",
        params![crate::ids::event_run(admission, workflow), admission, workflow, version, state, allowance],
    )?;
    Ok(())
}

/// Stores `event` with a run of each of `workflows`, each at its active version; the event's
/// admission id.
pub(super) fn store_for(
    tx: &Transaction<'_>,
    event: &Event,
    now: i64,
    workflows: &[(String, i64)],
) -> rusqlite::Result<i64> {
    let id = store_event(tx, event, now)?;
    for (workflow, version) in workflows {
        store_run(tx, id, workflow, Some(*version))?;
    }
    Ok(id)
}

/// Stores `event` with a run of every workflow subscribed to its kind; the event's admission id.
/// A paused persona holds its workflow's run, a retired workflow gets none, and one at its daily
/// cap misses the event: its id is stored all the same, so nothing is replayed after midnight.
pub(crate) fn store_for_subscribers(
    tx: &Transaction<'_>,
    event: &Event,
    now: i64,
) -> rusqlite::Result<i64> {
    let id = store_event(tx, event, now)?;
    let mut query = tx.prepare(
        "SELECT w.id, CASE WHEN w.state='enabled' AND p.state IS NOT 'paused' THEN w.active_version END
         FROM subscription s JOIN workflow w ON w.id=s.workflow_id LEFT JOIN persona p ON p.id=w.persona_id
         WHERE s.kind=?1 AND s.kind_version=?2 AND w.state<>'disabled' ORDER BY w.id",
    )?;
    let mut rows = query.query(params![event.kind, event.kind_version])?;
    while let Some(row) = rows.next()? {
        let workflow: String = row.get(0)?;
        if !super::limits::stopped_by_cap(tx, &workflow, now)? {
            store_run(tx, id, &workflow, row.get(1)?)?;
        }
    }
    Ok(id)
}

/// The allowance, in milliseconds, of `workflow`'s active version.
pub(super) fn pinned_allowance_ms(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
    tx.query_row(
        "SELECT json_extract(v.definition,'$.limits.allowance_s') * 1000 FROM workflow w
         JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
         WHERE w.id=?1",
        [workflow],
        |r| r.get(0),
    )
}

/// Bosco's own sources and the kinds of their events, there in every home before a workflow
/// subscribes to one.
pub(super) fn install_own_sources(connection: &mut Connection) -> rusqlite::Result<()> {
    let tx = connection.transaction()?;
    for (id, kind) in [
        (crate::notes::SOURCE, "owner"),
        (crate::clock::SOURCE, "clock"),
        (crate::owner_done::SOURCE, "kanban"),
        (super::calls::SOURCE, "workflow_call"),
    ] {
        tx.execute(
            "INSERT INTO source(id,kind) VALUES (?1,?2) ON CONFLICT(id) DO NOTHING",
            [id, kind],
        )?;
    }
    let [once, cron] = crate::clock::kind_definitions().map_err(abort)?;
    for (kind, version) in [
        (
            crate::notes::kind_definition().map_err(abort)?,
            crate::notes::KIND_VERSION,
        ),
        (once, crate::clock::KIND_VERSION),
        (cron, crate::clock::KIND_VERSION),
        (
            crate::owner_done::kind_definition().map_err(abort)?,
            crate::owner_done::KIND_VERSION,
        ),
    ] {
        tx.execute(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
             VALUES ('event_kind',?1,?2,?3,?4)
             ON CONFLICT(target_kind,target_id,version) DO UPDATE SET
             content_hash=excluded.content_hash, definition=excluded.definition
             WHERE definition_version.content_hash != excluded.content_hash",
            params![kind.id, version, kind.hash, kind.text],
        )?;
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An engine.db with an enabled workflow, one no longer valid, one whose persona is paused
    /// and a retired one, all waiting for `source.mail@1`.
    fn home() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::open_writer(&dir.path().join("engine.db")).unwrap();
        db.execute_batch(
            r#"INSERT INTO source(id,kind) VALUES('source.mail','http_input');
             INSERT INTO persona(id,state) VALUES ('p','paused');
             INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES
               ('event_kind','source.mail',1,'h','{}'),
               ('workflow','active',1,'h','{"limits":{"allowance_s":60}}'),
               ('workflow','invalid',1,'h','{}'),('workflow','paused',1,'h','{}'),('workflow','retired',1,'h','{}');
             INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES
               ('active',NULL,'parallel','enabled',1),('invalid',NULL,'parallel','invalid',1),
               ('paused','p','parallel','enabled',1),('retired',NULL,'parallel','disabled',1);
             INSERT INTO subscription(kind,kind_version,workflow_id)
               SELECT 'source.mail',1,id FROM workflow;"#,
        )
        .unwrap();
        (dir, db)
    }

    fn mail(payload: Value) -> Event {
        Event {
            source: "source.mail".into(),
            id: "m1".into(),
            kind: "source.mail".into(),
            kind_version: 1,
            occurred: "2026-12-03T13:02:00Z".into(),
            payload,
        }
    }

    #[test]
    fn an_event_queues_or_holds_one_run_per_workflow_and_is_known_again() {
        let (_dir, mut db) = home();
        let tx = db.transaction().unwrap();
        let event = mail(json!({"a": 1, "b": 2}));
        assert_eq!(already_stored(&tx, &event).unwrap(), None);
        let id = store_for_subscribers(&tx, &event, 1_000).unwrap();
        let runs: Vec<(String, String, Option<i64>, Option<i64>)> = tx
            .prepare("SELECT workflow_id,state,definition_version,remaining_allowance_ms FROM run ORDER BY workflow_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            runs,
            [
                ("active".into(), "queued".into(), Some(1), Some(60_000)),
                ("invalid".into(), "held".into(), None, None),
                ("paused".into(), "held".into(), None, None)
            ]
        );
        assert_eq!(already_stored(&tx, &event).unwrap(), Some((id, true)));
        let changed = mail(json!({"a": 1, "b": 3}));
        assert_eq!(already_stored(&tx, &changed).unwrap(), Some((id, false)));
    }

    #[test]
    fn an_admission_id_is_never_given_twice() {
        let (_dir, mut db) = home();
        let tx = db.transaction().unwrap();
        let first = store_event(&tx, &mail(json!({})), 1).unwrap();
        tx.execute("DELETE FROM event", []).unwrap();
        let second = store_event(&tx, &mail(json!({})), 1).unwrap();
        assert_eq!(second, first + 1);
    }
}
