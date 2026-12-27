//! ScheduledTasks the owner schedules: creation, stop, listing, and the claim of a due firing, each
//! one transaction. A claim advances the scheduled task past now and creates the task tracking the
//! firing, already running under the firing's lock, before any model is called: a claim
//! replayed after a crash finds nothing due, and an interrupted firing is a running delegation
//! the next start fails ([`Store::fail_interrupted_delegations`]), never run again.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::{ScheduledTaskItem, ScheduledTaskTask};
use assistant_core::extension::Manifest;
use assistant_core::kanban::task::Task;
use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState};
use assistant_core::time::cron::Cron;
use assistant_core::time::instant;
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::kanban::{check_task, insert_task, start_locked};
use super::proposals::settle as settle_proposal;
use super::views::{instant, invalid};
use super::{Store, StoreError};
use crate::kanban::{CreateResult, CreateTask};

/// The most scheduled tasks a list returns, newest first.
const LIST_LIMIT: i64 = 200;

/// A scheduled task as it is stored when created.
#[derive(Clone, Debug)]
pub(crate) struct NewScheduledTaskRow {
    pub id: String,
    pub persona: String,
    pub title: String,
    pub goal: String,
    pub interval_ms: Option<i64>,
    pub first_due: i64,
    pub created_at: i64,
    /// The kept display this scheduled task asks again, and the clock it follows.
    pub display: Option<DisplayClock>,
}

/// The occurrences of a display asked again: a cron expression in a zone.
#[derive(Clone, Debug)]
pub(crate) struct DisplayClock {
    pub display_id: String,
    pub cron: String,
    pub zone: String,
}

/// A rendez-vous as the engine holds it: its name, whether the owner paused it, and when it is
/// next due.
pub(crate) type MeetingRow = (String, bool, Option<i64>);

/// The zone a rendez-vous follows: the owner's, as it is now.
fn zone_now(tx: &Transaction<'_>) -> rusqlite::Result<String> {
    Ok(super::limits::owner_zone_name(tx)?
        .unwrap_or_else(|| assistant_core::time::zone::DEFAULT_ZONE.to_owned()))
}

/// Moves the deadlines of the rendez-vous to the hour they name in `zone`, the owner's new one.
/// One already due is left: it runs once.
pub(super) fn rezone_meetings(tx: &Transaction<'_>, zone: &str, now: i64) -> rusqlite::Result<()> {
    let all: Vec<(String, String)> = tx
        .prepare(
            "SELECT mm.scheduled_task_id, mm.cron FROM app_trigger mm JOIN scheduled_task m ON m.id=mm.scheduled_task_id
             WHERE m.state='active' AND m.next_due > ?1",
        )?
        .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (scheduled_task, cron) in all {
        let next = next_occurrence(&cron, zone, now).ok_or(rusqlite::Error::InvalidQuery)?;
        tx.execute(
            "UPDATE scheduled_task SET next_due=?2 WHERE id=?1",
            params![scheduled_task, next],
        )?;
    }
    Ok(())
}

/// Brings the scheduled tasks of extension `id` to what `manifest` declares, in the transaction that
/// records the approval; `None` for a removal. A rendez-vous left as it was keeps its hour, so
/// that an approval never makes a missed one run; a new hour counts from now.
pub(super) fn follow_meetings(
    tx: &Transaction<'_>,
    id: &str,
    manifest: Option<&Manifest>,
    now: i64,
) -> rusqlite::Result<()> {
    let zone = zone_now(tx)?;
    let had: Vec<(String, String, String, bool, String)> = tx
        .prepare(
            "SELECT mm.scheduled_task_id, mm.name, mm.cron, mm.paused, m.state FROM app_trigger mm
             JOIN scheduled_task m ON m.id=mm.scheduled_task_id WHERE mm.extension_id=?1",
        )?
        .query_map([id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let declared = manifest.map_or(&[][..], |manifest| &manifest.meetings);
    for (scheduled_task, name, ..) in &had {
        if !declared.iter().any(|meeting| meeting.name == *name) {
            tx.execute(
                "UPDATE scheduled_task SET state='stopped', next_due=NULL WHERE id=?1",
                [scheduled_task],
            )?;
        }
    }
    for meeting in declared {
        let cron = meeting.when.cron();
        let next = next_occurrence(&cron, &zone, now).ok_or(rusqlite::Error::InvalidQuery)?;
        // The task of a firing is the Coordinator's, who wrote the extension: the persona named for
        // the model step may not exist here, and a task for nobody would stop every scheduled task's claim.
        let persona = "coordinator";
        let goal = format!("Rendez-vous « {} » de l’extension « {id} »", meeting.title);
        match had.iter().find(|(_, name, ..)| *name == meeting.name) {
            None => {
                let scheduled_task = format!("app-trigger-{id}-{}", meeting.name);
                tx.execute(
                    "INSERT INTO scheduled_task(id,persona,title,goal,interval_ms,next_due,state,created_at)
                     VALUES (?1,?2,?3,?4,?5,?6,'active',?7)",
                    params![scheduled_task, persona, meeting.title, goal, meeting.when.period_ms(), next, now],
                )?;
                tx.execute(
                    "INSERT INTO app_trigger(scheduled_task_id,extension_id,name,cron,paused)
                     VALUES (?1,?2,?3,?4,0)",
                    params![scheduled_task, id, meeting.name, cron],
                )?;
            }
            Some((scheduled_task, _, was, paused, state)) => {
                tx.execute(
                    "UPDATE scheduled_task SET persona=?2, title=?3, goal=?4, interval_ms=?5 WHERE id=?1",
                    params![
                        scheduled_task,
                        persona,
                        meeting.title,
                        goal,
                        meeting.when.period_ms()
                    ],
                )?;
                if !paused && (*was != cron || state != "active") {
                    tx.execute(
                        "UPDATE scheduled_task SET state='active', next_due=?2 WHERE id=?1",
                        params![scheduled_task, next],
                    )?;
                }
                tx.execute(
                    "UPDATE app_trigger SET cron=?2 WHERE scheduled_task_id=?1",
                    params![scheduled_task, cron],
                )?;
            }
        }
    }
    Ok(())
}

/// The first occurrence of `cron` in `zone` after `now`.
pub(crate) fn next_occurrence(cron: &str, zone: &str, now: i64) -> Option<i64> {
    let cron = Cron::parse(cron).ok()?;
    let zone = assistant_core::time::zone::named_zone(zone)?.1;
    let after = instant::from_ms(now)?;
    let next = cron.next_after(after, zone).ok()??;
    instant::to_ms(next)
}

/// A claimed firing: the scheduled task as it is now (advanced) and the task running for it.
#[derive(Clone, Debug)]
pub(crate) struct ClaimedRow {
    pub scheduled_task: ScheduledTaskItem,
    /// The extension and the rendez-vous this firing is for.
    pub meeting: Option<(String, String)>,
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

/// A due scheduled task as a claim reads it: id, persona, title, goal, interval, deadline, and the
/// state of its last task, then the clock of a display asked again.
type DueRow = (
    String,
    String,
    String,
    String,
    Option<i64>,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

const COLUMNS: &str = "m.id,m.persona,m.title,m.goal,m.interval_ms,m.next_due,m.state,m.created_at,m.last_fired_at,m.last_task_id,t.state,d.display_id";
const FROM: &str = "FROM scheduled_task m LEFT JOIN task t ON t.id = m.last_task_id
    LEFT JOIN scheduled_task_display d ON d.scheduled_task_id = m.id";

fn scheduled_task_item(row: &Row<'_>) -> rusqlite::Result<ScheduledTaskItem> {
    let interval: Option<i64> = row.get(4)?;
    let last_task: Option<String> = row.get(9)?;
    Ok(ScheduledTaskItem {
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
            Some(id) => Some(ScheduledTaskTask {
                id,
                state: row.get(10)?,
            }),
            None => None,
        },
        display_id: row.get(11)?,
    })
}

fn scheduled_task_by_id(
    tx: &Transaction<'_>,
    id: &str,
) -> rusqlite::Result<Option<ScheduledTaskItem>> {
    tx.query_row(
        &format!("SELECT {COLUMNS} {FROM} WHERE m.id=?1"),
        [id],
        scheduled_task_item,
    )
    .optional()
}

/// Stores a new active scheduled task, unless `max_active` scheduled tasks are already active.
pub(super) fn insert_scheduled_task(
    tx: &Transaction<'_>,
    scheduled_task: &NewScheduledTaskRow,
    max_active: i64,
) -> rusqlite::Result<Option<ScheduledTaskItem>> {
    let active: i64 = tx.query_row(
        "SELECT count(*) FROM scheduled_task WHERE state='active'
           AND NOT EXISTS (SELECT 1 FROM app_trigger mm WHERE mm.scheduled_task_id=scheduled_task.id)",
        [],
        |r| r.get(0),
    )?;
    if active >= max_active {
        return Ok(None);
    }
    tx.execute(
        "INSERT INTO scheduled_task(id,persona,title,goal,interval_ms,next_due,state,created_at)
         VALUES (?1,?2,?3,?4,?5,?6,'active',?7)",
        params![
            scheduled_task.id,
            scheduled_task.persona,
            scheduled_task.title,
            scheduled_task.goal,
            scheduled_task.interval_ms,
            scheduled_task.first_due,
            scheduled_task.created_at
        ],
    )?;
    if let Some(clock) = &scheduled_task.display {
        tx.execute(
            "INSERT INTO scheduled_task_display(scheduled_task_id,display_id,cron,zone) VALUES (?1,?2,?3,?4)",
            params![scheduled_task.id, clock.display_id, clock.cron, clock.zone],
        )?;
    }
    scheduled_task_by_id(tx, &scheduled_task.id)
}

impl Store {
    /// Stores a new active scheduled task, unless `max_active` scheduled tasks are already active.
    pub(crate) async fn create_scheduled_task(
        &self,
        scheduled_task: NewScheduledTaskRow,
        max_active: i64,
        settles: Option<String>,
    ) -> Result<Option<ScheduledTaskItem>, StoreError> {
        self.write(move |tx| {
            let created = insert_scheduled_task(tx, &scheduled_task, max_active)?;
            if let (Some(_), Some(proposal)) = (&created, &settles) {
                settle_proposal(tx, proposal, "accepted")?;
            }
            Ok(created)
        })
        .await
    }

    /// Stops scheduled task `id`'s future firings if it is active; a task already started is left to
    /// finish.
    pub(crate) async fn stop_scheduled_task(
        &self,
        id: String,
    ) -> Result<(Stopped, Option<ScheduledTaskItem>), StoreError> {
        self.write(move |tx| {
            let Some(scheduled_task) = scheduled_task_by_id(tx, &id)? else {
                return Ok((Stopped::Missing, None));
            };
            // A rendez-vous is paused and resumed on its extension's page, never stopped here.
            let meeting = tx
                .prepare("SELECT 1 FROM app_trigger WHERE scheduled_task_id=?1")?
                .exists([&id])?;
            if meeting || scheduled_task.state != "active" {
                return Ok((Stopped::Refused, Some(scheduled_task)));
            }
            tx.execute(
                "UPDATE scheduled_task SET state='stopped', next_due=NULL WHERE id=?1 AND state='active'",
                [&id],
            )?;
            Ok((Stopped::Done, scheduled_task_by_id(tx, &id)?))
        })
        .await
    }

    /// Claims the earliest scheduled task due at `now` whose last task no longer runs: advances it
    /// past `now` (a one-shot is done, a recurring one moves to its next occurrence after now,
    /// the ones it missed coalesced into this firing) and creates task `task_id`, the owner's,
    /// assigned to the scheduled task's persona and running under `lock` for `lease_ms`. A due scheduled task
    /// whose last task still runs is advanced the same way without a firing: its occurrence is
    /// skipped, never queued behind the running one. `None` when nothing is due.
    pub(crate) async fn claim_due_scheduled_task(
        &self,
        now: i64,
        task_id: String,
        lock: String,
        lease_ms: i64,
    ) -> Result<Option<ClaimedRow>, StoreError> {
        self.write(move |tx| {
            let due: Vec<DueRow> = tx
                .prepare(
                    "SELECT m.id, m.persona, m.title, m.goal, m.interval_ms, m.next_due, t.state,
                            d.cron, d.zone, mm.cron, mm.extension_id, mm.name
                     FROM scheduled_task m LEFT JOIN task t ON t.id = m.last_task_id
                     LEFT JOIN scheduled_task_display d ON d.scheduled_task_id = m.id
                     LEFT JOIN app_trigger mm ON mm.scheduled_task_id = m.id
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
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let owner = zone_now(tx)?;
            for (
                id,
                persona,
                title,
                goal,
                interval,
                next_due,
                last_state,
                cron,
                zone,
                at,
                extension,
                name,
            ) in due
            {
                let (cron, zone) = match at {
                    Some(at) => (Some(at), Some(owner.clone())),
                    None => (cron, zone),
                };
                let following = interval.map(|interval| {
                    let missed = (now - next_due) / interval + 1;
                    let stepped = next_due.saturating_add(missed.saturating_mul(interval));
                    cron.as_deref()
                        .zip(zone.as_deref())
                        .and_then(|(cron, zone)| next_occurrence(cron, zone, now))
                        .unwrap_or(stepped)
                });
                match following {
                    Some(next) => tx.execute(
                        "UPDATE scheduled_task SET next_due=?2 WHERE id=?1",
                        params![id, next],
                    )?,
                    None => tx.execute(
                        "UPDATE scheduled_task SET state='done', next_due=NULL WHERE id=?1",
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
                            category: "scheduled_task".into(),
                            state: TaskState::Todo,
                            assignee: Assignee::Persona(persona),
                            creator: Creator::Owner,
                            parent: None,
                            required_rights: vec![],
                            due_at_ms: None,
                            expires_at_ms: None,
                            data: Some(serde_json::json!({"scheduled_task_id": id})),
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
                    "UPDATE scheduled_task SET last_task_id=?2, last_fired_at=?3 WHERE id=?1",
                    params![id, task_id, now],
                )?;
                let scheduled_task =
                    scheduled_task_by_id(tx, &id)?.ok_or(rusqlite::Error::InvalidQuery)?;
                return Ok(Some(ClaimedRow {
                    scheduled_task,
                    meeting: extension.zip(name),
                    task_id,
                    generation,
                }));
            }
            Ok(None)
        })
        .await
    }

    /// When the next active scheduled task is due, in milliseconds since the epoch.
    pub(crate) fn next_scheduled_task_due(&self) -> Result<Option<i64>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT min(next_due) FROM scheduled_task WHERE state='active'",
                [],
                |r| r.get(0),
            )
        })
    }

    /// The rendez-vous of extension `id`, those a version no longer declares included.
    pub(crate) fn meetings_of(&self, id: String) -> Result<Vec<MeetingRow>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT mm.name, mm.paused, m.next_due FROM app_trigger mm
                 JOIN scheduled_task m ON m.id=mm.scheduled_task_id WHERE mm.extension_id=?1 ORDER BY mm.name",
            )?
            .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
        })
    }

    /// The owner's pause and resume. Resuming counts from now: what was due meanwhile is not run.
    pub(crate) async fn pause_meeting(
        &self,
        id: String,
        name: String,
        paused: bool,
        now: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let found: Option<(String, String)> = tx
                .query_row(
                    "SELECT scheduled_task_id, cron FROM app_trigger WHERE extension_id=?1 AND name=?2",
                    [&id, &name],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((scheduled_task, cron)) = found else {
                return Ok(false);
            };
            tx.execute(
                "UPDATE app_trigger SET paused=?2 WHERE scheduled_task_id=?1",
                params![scheduled_task, paused],
            )?;
            if paused {
                tx.execute(
                    "UPDATE scheduled_task SET state='stopped', next_due=NULL WHERE id=?1",
                    [&scheduled_task],
                )?;
            } else {
                let next = next_occurrence(&cron, &zone_now(tx)?, now)
                    .ok_or(rusqlite::Error::InvalidQuery)?;
                tx.execute(
                    "UPDATE scheduled_task SET state='active', next_due=?2 WHERE id=?1",
                    params![scheduled_task, next],
                )?;
            }
            Ok(true)
        })
        .await
    }

    /// ScheduledTasks newest first: the active ones only, or all.
    pub(crate) fn scheduled_tasks(
        &self,
        active_only: bool,
    ) -> Result<Vec<ScheduledTaskItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {COLUMNS} {FROM} WHERE (?1 = 0 OR m.state='active')
                   AND NOT EXISTS (SELECT 1 FROM app_trigger mm WHERE mm.scheduled_task_id=m.id)
                 ORDER BY m.created_at DESC, m.id DESC LIMIT ?2"
            ))?
            .query_map(
                params![i64::from(active_only), LIST_LIMIT],
                scheduled_task_item,
            )?
            .collect()
        })
    }
}

/// The last scheduled task made to ask display `id` again, whatever its state.
pub(super) fn scheduled_task_of_display(
    tx: &Transaction<'_>,
    id: &str,
) -> rusqlite::Result<Option<ScheduledTaskItem>> {
    tx.query_row(
        &format!(
            "SELECT {COLUMNS} {FROM} WHERE d.display_id=?1 ORDER BY m.created_at DESC LIMIT 1"
        ),
        [id],
        scheduled_task_item,
    )
    .optional()
}
