//! Cross-run keyed membership per workflow: keys are remembered across a workflow's runs and
//! versions, bounded per set, and checked or added inside a checkpoint transaction.
#![allow(clippy::disallowed_macros)]

use assistant_core::time::instant;
use rusqlite::{Transaction, params};

use super::{Store, StoreError};

/// The most keys one workflow set keeps. A workflow that runs on a busy source could otherwise
/// grow its seen set without limit; 10 000 distinct URLs per set is far beyond a useful morning
/// feed and keeps each set small enough to evict cheaply. Adding a key past the bound evicts the
/// oldest keys of that set (lowest `seq`) in the same transaction, so a very old item may come
/// back later — the bound is a memory of the recent feed, not a permanent archive.
pub(crate) const SEEN_KEYS_PER_SET: usize = 10_000;

/// One set's membership summary for the workflow detail: how many keys it holds and the last
/// key added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SeenSet {
    pub set: String,
    pub count: u64,
    pub last_key: String,
}

/// What a seen step does with its key: check whether an earlier commit added it, or add it now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SeenMode {
    Check,
    Add,
}

/// The membership operation a checkpoint commits in its transaction, after the run's fence: the
/// driver has already evaluated and bounded the key. The boolean result (`seen` or `added`) is
/// built there from the store and returned as the step's committed result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SeenOperation {
    pub(crate) set: String,
    pub(crate) key: String,
    pub(crate) mode: SeenMode,
}

/// Whether `key` is already in the workflow's `set`.
pub(crate) fn is_seen(
    tx: &Transaction<'_>,
    workflow_id: &str,
    set: &str,
    key: &str,
) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM seen_key WHERE workflow_id=?1 AND set_name=?2 AND key=?3)",
        params![workflow_id, set, key],
        |row| row.get(0),
    )
}

/// Adds `key` to the workflow's `set` for `run_id` at Unix-millisecond `now`, returning whether it
/// was not there before. Adding past [`SEEN_KEYS_PER_SET`] evicts the oldest keys of that set in
/// the same transaction.
pub(crate) fn add_seen(
    tx: &Transaction<'_>,
    workflow_id: &str,
    set: &str,
    key: &str,
    run_id: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    add_seen_with_limit(tx, workflow_id, set, key, run_id, now, SEEN_KEYS_PER_SET)
}

fn add_seen_with_limit(
    tx: &Transaction<'_>,
    workflow_id: &str,
    set: &str,
    key: &str,
    run_id: &str,
    now: i64,
    limit: usize,
) -> rusqlite::Result<bool> {
    let added = tx.execute(
        "INSERT INTO seen_key(workflow_id,set_name,key,added_at,run_id)
         VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT(workflow_id,set_name,key) DO NOTHING",
        params![workflow_id, set, key, instant::text_or_empty(now), run_id],
    )? > 0;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM seen_key WHERE workflow_id=?1 AND set_name=?2",
        params![workflow_id, set],
        |row| row.get(0),
    )?;
    if count > limit {
        tx.execute(
            "DELETE FROM seen_key WHERE seq IN (
                SELECT seq FROM seen_key
                 WHERE workflow_id=?1 AND set_name=?2
                 ORDER BY seq LIMIT ?3
            )",
            params![workflow_id, set, count - limit],
        )?;
    }
    Ok(added)
}

impl Store {
    /// Each set of workflow `workflow_id`, ordered by set name, with its key count and last added
    /// key.
    pub(crate) fn seen_summary(&self, workflow_id: String) -> Result<Vec<SeenSet>, StoreError> {
        self.read(move |tx| {
            tx.prepare(
                "SELECT s.set_name, COUNT(*),
                        (SELECT k.key FROM seen_key k
                          WHERE k.workflow_id=s.workflow_id AND k.set_name=s.set_name
                          ORDER BY k.seq DESC LIMIT 1)
                   FROM seen_key s
                  WHERE s.workflow_id=?1
                  GROUP BY s.set_name
                  ORDER BY s.set_name",
            )?
            .query_map([&workflow_id], |row| {
                let count: i64 = row.get(1)?;
                Ok(SeenSet {
                    set: row.get(0)?,
                    count: u64::try_from(count)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, count))?,
                    last_key: row.get(2)?,
                })
            })?
            .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("engine.db")).unwrap();
        (dir, store)
    }

    #[tokio::test]
    async fn add_returns_true_once_and_is_seen_reads_before_and_after() {
        let (_dir, store) = store();
        let outcome = store
            .write(|tx| {
                let before = is_seen(tx, "wf", "offers", "u1")?;
                let first = add_seen(tx, "wf", "offers", "u1", "run1", 1_000)?;
                let second = add_seen(tx, "wf", "offers", "u1", "run2", 2_000)?;
                let after = is_seen(tx, "wf", "offers", "u1")?;
                Ok((before, first, second, after))
            })
            .await
            .unwrap();
        assert_eq!(outcome, (false, true, false, true));
    }

    #[tokio::test]
    async fn two_workflows_two_sets_and_two_keys_are_independent() {
        let (_dir, store) = store();
        let outcome = store
            .write(|tx| {
                assert!(add_seen(tx, "wf1", "offers", "u1", "run1", 1)?);
                Ok((
                    is_seen(tx, "wf2", "offers", "u1")?,
                    is_seen(tx, "wf1", "other", "u1")?,
                    is_seen(tx, "wf1", "offers", "u2")?,
                    is_seen(tx, "wf1", "offers", "u1")?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(outcome, (false, false, false, true));
    }

    #[tokio::test]
    async fn eviction_keeps_the_newest_bound_and_drops_the_oldest() {
        let (_dir, store) = store();
        let keys = store
            .write(|tx| {
                for i in 0..6 {
                    add_seen_with_limit(
                        tx,
                        "wf",
                        "small",
                        &format!("k{i}"),
                        "run",
                        1_000 + i,
                        3,
                    )?;
                }
                tx.prepare(
                    "SELECT key FROM seen_key WHERE workflow_id='wf' AND set_name='small' ORDER BY seq",
                )?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
            })
            .await
            .unwrap();
        assert_eq!(keys, ["k3", "k4", "k5"]);
    }

    #[tokio::test]
    async fn the_set_bound_is_ten_thousand_keys() {
        assert_eq!(SEEN_KEYS_PER_SET, 10_000);
        let (_dir, store) = store();
        let (count, oldest) = store
            .write(|tx| {
                {
                    let mut insert = tx.prepare(
                        "INSERT INTO seen_key(workflow_id,set_name,key,added_at,run_id)
                         VALUES ('wf','s',?1,'t','run')",
                    )?;
                    for i in 0..SEEN_KEYS_PER_SET {
                        insert.execute([format!("k{i}")])?;
                    }
                }
                add_seen(tx, "wf", "s", "new", "run", 1)?;
                let count: i64 = tx.query_row(
                    "SELECT count(*) FROM seen_key WHERE workflow_id='wf' AND set_name='s'",
                    [],
                    |row| row.get(0),
                )?;
                let oldest: String = tx.query_row(
                    "SELECT key FROM seen_key WHERE workflow_id='wf' AND set_name='s' ORDER BY seq LIMIT 1",
                    [],
                    |row| row.get(0),
                )?;
                Ok((count, oldest))
            })
            .await
            .unwrap();
        assert_eq!(count, SEEN_KEYS_PER_SET as i64);
        assert_eq!(oldest, "k1");
    }

    #[tokio::test]
    async fn summary_lists_sets_in_name_order_with_count_and_last_key() {
        let (_dir, store) = store();
        store
            .write(|tx| {
                add_seen(tx, "wf", "zeta", "z1", "run", 10)?;
                add_seen(tx, "wf", "alpha", "a1", "run", 11)?;
                add_seen(tx, "wf", "alpha", "a2", "run", 12)?;
                add_seen(tx, "other", "alpha", "x", "run", 13)?;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(
            store.seen_summary("wf".into()).unwrap(),
            vec![
                SeenSet {
                    set: "alpha".into(),
                    count: 2,
                    last_key: "a2".into(),
                },
                SeenSet {
                    set: "zeta".into(),
                    count: 1,
                    last_key: "z1".into(),
                },
            ]
        );
        assert!(store.seen_summary("absent".into()).unwrap().is_empty());
    }
}
