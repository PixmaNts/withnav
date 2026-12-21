//! Missions the owner schedules: creation, stop, listing, and the claim of a due firing, each
//! one transaction. A claim advances the mission past now and creates the task tracking the
//! firing, already running under the firing's lock, before any model is called: a claim
//! replayed after a crash finds nothing due, and an interrupted firing is a running delegation
//! the next start fails ([`Store::fail_interrupted_delegations`]), never run again.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::{MissionItem, MissionTask};
use assistant_core::kanban::task::Task;
use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState};
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::kanban::{check_task, insert_task, start_locked};
use super::views::{instant, invalid};
use super::{Store, StoreError};
use crate::kanban::{CreateResult, CreateTask};

/// The most missions a list returns, newest first.
const LIST_LIMIT: i64 = 200;

/// A mission as it is stored when created.
#[derive(Clone, Debug)]
pub(crate) struct NewMissionRow {
    pub id: String,
    pub persona: String,
    pub title: String,
    pub goal: String,
    pub interval_ms: Option<i64>,
    pub first_due: i64,
    pub created_at: i64,
}

/// A claimed firing: the mission as it is now (advanced) and the task running for it.
#[derive(Clone, Debug)]
pub(crate) struct ClaimedRow {
    pub mission: MissionItem,
    pub task_id: String,
    pub generation: u64,
}

/// What a stop did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    Done,
    Missing,
    /// Not active any more.
    Refused,
}

/// A due mission as a claim reads it: id, persona, title, goal, interval, deadline, and the
/// state of its last task.
type DueRow = (
    String,
    String,
    String,
    String,
    Option<i64>,
    i64,
    Option<String>,
);

const COLUMNS: &str = "m.id,m.persona,m.title,m.goal,m.interval_ms,m.next_due,m.state,m.created_at,m.last_fired_at,m.last_task_id,t.state";
const FROM: &str = "FROM mission m LEFT JOIN task t ON t.id = m.last_task_id";

fn mission_item(row: &Row<'_>) -> rusqlite::Result<MissionItem> {
    let interval: Option<i64> = row.get(4)?;
    let last_task: Option<String> = row.get(9)?;
    Ok(MissionItem {
        id: row.get(0)?,
        persona: row.get(1)?,
        title: row.get(2)?,
        goal: row.get(3)?,
        kind: if interval.is_some() { "every" } else { "once" }.into(),
        every_minutes: interval.map(|ms| (ms / 60_000).unsigned_abs()),
        next_due_at: instant(row, 5)?,
        state: row.get(6)?,
        created_at: instant(row, 7)?.ok_or_else(|| invalid(7, "no creation time"))?,
        last_fired_at: instant(row, 8)?,
        last_task: match last_task {
            Some(id) => Some(MissionTask {
                id,
                state: row.get(10)?,
            }),
            None => None,
        },
    })
}

fn mission_by_id(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<MissionItem>> {
    tx.query_row(
        &format!("SELECT {COLUMNS} {FROM} WHERE m.id=?1"),
        [id],
        mission_item,
    )
    .optional()
}

impl Store {
    /// Stores a new active mission, unless `max_active` missions are already active.
    pub(crate) async fn create_mission(
        &self,
        mission: NewMissionRow,
        max_active: i64,
    ) -> Result<Option<MissionItem>, StoreError> {
        self.write(move |tx| {
            let active: i64 = tx.query_row(
                "SELECT count(*) FROM mission WHERE state='active'",
                [],
                |r| r.get(0),
            )?;
            if active >= max_active {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO mission(id,persona,title,goal,interval_ms,next_due,state,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,'active',?7)",
                params![
                    mission.id,
                    mission.persona,
                    mission.title,
                    mission.goal,
                    mission.interval_ms,
                    mission.first_due,
                    mission.created_at
                ],
            )?;
            mission_by_id(tx, &mission.id)
        })
        .await
    }

    /// Stops mission `id`'s future firings if it is active; a task already started is left to
    /// finish.
    pub(crate) async fn stop_mission(
        &self,
        id: String,
    ) -> Result<(Stopped, Option<MissionItem>), StoreError> {
        self.write(move |tx| {
            let Some(mission) = mission_by_id(tx, &id)? else {
                return Ok((Stopped::Missing, None));
            };
            if mission.state != "active" {
                return Ok((Stopped::Refused, Some(mission)));
            }
            tx.execute(
                "UPDATE mission SET state='stopped', next_due=NULL WHERE id=?1 AND state='active'",
                [&id],
            )?;
            Ok((Stopped::Done, mission_by_id(tx, &id)?))
        })
        .await
    }

    /// Claims the earliest mission due at `now` whose last task no longer runs: advances it
    /// past `now` (a one-shot is done, a recurring one moves to its next occurrence after now,
    /// the ones it missed coalesced into this firing) and creates task `task_id`, the owner's,
    /// assigned to the mission's persona and running under `lock` for `lease_ms`. A due mission
    /// whose last task still runs is advanced the same way without a firing: its occurrence is
    /// skipped, never queued behind the running one. `None` when nothing is due.
    pub(crate) async fn claim_due_mission(
        &self,
        now: i64,
        task_id: String,
        lock: String,
        lease_ms: i64,
    ) -> Result<Option<ClaimedRow>, StoreError> {
        self.write(move |tx| {
            let due: Vec<DueRow> = tx
                .prepare(
                    "SELECT m.id, m.persona, m.title, m.goal, m.interval_ms, m.next_due, t.state
                     FROM mission m LEFT JOIN task t ON t.id = m.last_task_id
                     WHERE m.state='active' AND m.next_due <= ?1 ORDER BY m.next_due, m.id",
                )?
                .query_map([now], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (id, persona, title, goal, interval, next_due, last_state) in due {
                let following = interval.map(|interval| {
                    let missed = (now - next_due) / interval + 1;
                    next_due.saturating_add(missed.saturating_mul(interval))
                });
                match following {
                    Some(next) => tx.execute(
                        "UPDATE mission SET next_due=?2 WHERE id=?1",
                        params![id, next],
                    )?,
                    None => tx.execute(
                        "UPDATE mission SET state='done', next_due=NULL WHERE id=?1",
                        [&id],
                    )?,
                };
                if last_state.as_deref() == Some("running") {
                    continue;
                }
                let checked = check_task(
                    CreateTask {
                        task: Task {
                            id: task_id.clone(),
                            title,
                            description: goal,
                            kind: TaskKind::Task,
                            category: "mission".into(),
                            state: TaskState::Todo,
                            assignee: Assignee::Persona(persona),
                            creator: Creator::Owner,
                            parent: None,
                            required_rights: vec![],
                            due_at_ms: None,
                            expires_at_ms: None,
                            data: Some(serde_json::json!({"mission_id": id})),
                            source_label: None,
                            result: None,
                            evidence: vec![],
                            waiting_for: None,
                            block_reason: None,
                            wake_reason: None,
                            lock: None,
                            last_lock_generation: 0,
                            ever_terminal: false,
                            revision: 0,
                        },
                        creator: Creator::Owner,
                        coordinator: "coordinator".into(),
                        incident: None,
                        result_request: false,
                        after: vec![],
                    },
                    false,
                    false,
                )
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
                if insert_task(tx, &checked)? != CreateResult::Created {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                let generation = start_locked(tx, &task_id, &lock, now, lease_ms)?
                    .ok_or(rusqlite::Error::InvalidQuery)?;
                tx.execute(
                    "UPDATE mission SET last_task_id=?2, last_fired_at=?3 WHERE id=?1",
                    params![id, task_id, now],
                )?;
                let mission = mission_by_id(tx, &id)?.ok_or(rusqlite::Error::InvalidQuery)?;
                return Ok(Some(ClaimedRow {
                    mission,
                    task_id,
                    generation,
                }));
            }
            Ok(None)
        })
        .await
    }

    /// When the next active mission is due, in milliseconds since the epoch.
    pub(crate) fn next_mission_due(&self) -> Result<Option<i64>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT min(next_due) FROM mission WHERE state='active'",
                [],
                |r| r.get(0),
            )
        })
    }

    /// Missions newest first: the active ones only, or all.
    pub(crate) fn missions(&self, active_only: bool) -> Result<Vec<MissionItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {COLUMNS} {FROM} WHERE (?1 = 0 OR m.state='active')
                 ORDER BY m.created_at DESC, m.id DESC LIMIT ?2"
            ))?
            .query_map(params![i64::from(active_only), LIST_LIMIT], mission_item)?
            .collect()
        })
    }
}
