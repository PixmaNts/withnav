//! The identifiers the engine composes in more than one place, or rebuilds or matches in SQL. Each
//! is stored, so its text never changes. A query uses the SQL form written under the Rust one: the
//! two must say the same.
//!
//! An identifier with a single writer that is looked up only through that writer stays with it:
//! the recurring clock's occurrence ids (built on [`cron_prefix`]), `notes::event_id`, the `persona-attempt:` incident
//! (`store/kanban/delegation.rs`), the `home-restored:` and `home-restored-in-use:` incidents
//! (`store/restored.rs`), and the request ids of questions (`ask:` in `workers/drive/waits.rs`;
//! `<kind>:<id>:<version>` in `store/definitions` and `store/apps.rs`).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The run of `workflow` for the event admitted as `admission`.
pub(crate) fn event_run(admission: i64, workflow: &str) -> String {
    format!("event:{admission}:{workflow}")
}

/// The task `node` creates at `iteration` of `run`.
pub(crate) fn step_task(run: &str, node: &str, iteration: impl std::fmt::Display) -> String {
    format!("run:{run}:{node}:{iteration}")
}

/// Whether the task id in `$id` is a [`step_task`] of the run in `$run`, as a range the id
/// index serves (`;` follows `:`).
macro_rules! sql_step_task_of {
    ($id:literal, $run:literal) => {
        concat!(
            $id,
            " >= 'run:' || ",
            $run,
            " || ':' AND ",
            $id,
            " < 'run:' || ",
            $run,
            " || ';'"
        )
    };
}

/// What names the call `node` of `run` makes to another workflow.
pub(crate) fn call_request(run: &str, node: &str) -> String {
    format!("{run}:{node}")
}

/// The call numbered `seq` of the agent step `node` of `run`.
pub(crate) fn agent_call(run: &str, node: &str, seq: impl std::fmt::Display) -> String {
    format!("agent:{run}:{node}:{seq}")
}

/// The incident task of an effect or agent call whose outcome is unknown.
pub(crate) fn effect_recovery(effect: &str) -> String {
    format!("effect-recovery:{effect}")
}

/// The [`effect_recovery`] of an [`agent_call`].
macro_rules! sql_agent_call_recovery {
    ($run:literal, $node:literal, $seq:literal) => {
        concat!(
            "'effect-recovery:agent:' || ",
            $run,
            " || ':' || ",
            $node,
            " || ':' || ",
            $seq
        )
    };
}

/// The incident task of the failure that invalidated `workflow`, raised by `run`.
pub(crate) fn workflow_failure(workflow: &str, run: &str) -> String {
    format!("workflow-failure:{workflow}:{run}")
}

macro_rules! sql_workflow_failure {
    ($workflow:literal, $run:literal) => {
        concat!("'workflow-failure:' || ", $workflow, " || ':' || ", $run)
    };
}

/// The receipt of the tool call `node` of `run` makes at `iteration`.
pub(crate) fn tool_effect(run: &str, node: &str, iteration: impl std::fmt::Display) -> String {
    format!("tool:{run}:{node}:{iteration}")
}

/// Whether the effect id in `$id` is a [`tool_effect`].
macro_rules! sql_tool_effect {
    ($id:literal) => {
        concat!($id, " LIKE 'tool:%'")
    };
}

/// The event of the one instant of `workflow`'s version `version`.
pub(crate) fn once_event(workflow: &str, version: i64) -> String {
    format!("once:{workflow}:{version}")
}

macro_rules! sql_once_event {
    ($workflow:literal, $version:literal) => {
        concat!("'once:' || ", $workflow, " || ':' || ", $version)
    };
}

/// What the events of every occurrence of `workflow`'s version `version` start with.
pub(crate) fn cron_prefix(workflow: &str, version: i64) -> String {
    format!("cron:{workflow}:{version}:")
}

/// Whether the event id in `$id` is a scheduled occurrence: the [`cron_prefix`] and one
/// 20-character instant. A start by hand is longer, so it is not one.
macro_rules! sql_cron_occurrence {
    ($id:literal, $workflow:literal, $version:literal) => {
        concat!(
            $id,
            " > 'cron:' || ",
            $workflow,
            " || ':' || ",
            $version,
            " || ':' AND ",
            $id,
            " < 'cron:' || ",
            $workflow,
            " || ':' || ",
            $version,
            " || ';' AND length(",
            $id,
            ") = length('cron:' || ",
            $workflow,
            " || ':' || ",
            $version,
            " || ':') + 20"
        )
    };
}

/// The id of the event the clock admitted last for `$workflow`'s version `$version`, or NULL:
/// its one instant, or its latest occurrence.
macro_rules! sql_clock_receipt {
    ($workflow:literal, $version:literal) => {
        concat!(
            "COALESCE((SELECT e.event_id FROM event e WHERE e.source_id='clock' AND e.event_id=",
            $crate::ids::sql_once_event!($workflow, $version),
            "), (SELECT MAX(e.event_id) FROM event e WHERE e.source_id='clock' AND ",
            $crate::ids::sql_cron_occurrence!("e.event_id", $workflow, $version),
            "))"
        )
    };
}

/// What the event of a start by hand of `workflow`'s version `version` holds, between the source
/// and the instant.
pub(crate) fn hand_marker(workflow: &str, version: i64) -> String {
    format!("{workflow}:{version}:hand:")
}

macro_rules! sql_hand_marker {
    ($workflow:literal, $version:literal) => {
        concat!($workflow, " || ':' || ", $version, " || ':hand:'")
    };
}

/// The event of a start by hand at `now_ms`, of a recurring workflow or of a one-instant one: it
/// holds the [`hand_marker`] and is no scheduled occurrence.
pub(crate) fn hand_event(recurring: bool, workflow: &str, version: i64, now_ms: i64) -> String {
    if recurring {
        format!("{}hand:{now_ms}", cron_prefix(workflow, version))
    } else {
        format!("{}:hand:{now_ms}", once_event(workflow, version))
    }
}

/// The event of the transition that left `task` at `revision`.
pub(crate) fn owner_done_event(task: &str, revision: u64) -> String {
    format!("owner_done:{task}:{revision}")
}

/// [`owner_done_event`] of two SQL expressions.
macro_rules! sql_owner_done_event {
    ($task:expr, $revision:expr) => {
        concat!("'owner_done:' || ", $task, " || ':' || ", $revision)
    };
}

pub(crate) use {
    sql_agent_call_recovery, sql_clock_receipt, sql_cron_occurrence, sql_hand_marker,
    sql_once_event, sql_owner_done_event, sql_step_task_of, sql_tool_effect, sql_workflow_failure,
};

/// `<prefix>-` and 16 hex digits drawn from the process's random hash keys, the clock and a
/// counter, so two ids drawn in the same instant still differ.
pub(crate) fn fresh_id(prefix: &str, now: SystemTime) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    );
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{prefix}-{:016x}", hasher.finish())
}

#[cfg(test)]
#[allow(clippy::disallowed_types)]
mod tests {
    use super::*;

    // Given each identifier composed in Rust and by the SQL that rebuilds it from columns
    // When both are read
    // Then they are the stored text, and each range holds its own run or version and no other
    #[test]
    fn a_query_rebuilds_the_identifiers_the_engine_writes() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let sql = |expression: &str| -> String {
            db.query_row(&format!("SELECT {expression}"), [], |r| r.get(0))
                .unwrap()
        };
        let holds = |condition: &str, id: &str| -> bool {
            db.query_row(&format!("SELECT {condition}"), [id], |r| r.get(0))
                .unwrap()
        };

        let run = event_run(7, "w");
        assert_eq!(run, "event:7:w");
        assert_eq!(step_task(&run, "n", 2), "run:event:7:w:n:2");
        let of_run = sql_step_task_of!("?1", "'event:7:w'");
        assert!(holds(of_run, &step_task(&run, "n", 2)));
        assert!(!holds(of_run, &step_task("event:7:w2", "n", 2)));

        assert_eq!(call_request(&run, "n"), "event:7:w:n");
        let call = agent_call(&run, "n", 3);
        assert_eq!(call, "agent:event:7:w:n:3");
        assert_eq!(
            sql(sql_agent_call_recovery!("'event:7:w'", "'n'", "3")),
            effect_recovery(&call)
        );
        assert_eq!(effect_recovery("e"), "effect-recovery:e");
        assert_eq!(workflow_failure("w", &run), "workflow-failure:w:event:7:w");
        assert_eq!(
            sql(sql_workflow_failure!("'w'", "'event:7:w'")),
            workflow_failure("w", &run)
        );

        assert_eq!(once_event("w", 2), "once:w:2");
        assert_eq!(sql(sql_once_event!("'w'", "2")), once_event("w", 2));
        assert_eq!(cron_prefix("w", 2), "cron:w:2:");
        let occurrence = sql_cron_occurrence!("?1", "'w'", "2");
        assert!(holds(occurrence, "cron:w:2:2026-12-15T13:00:00Z"));
        assert!(!holds(occurrence, "cron:w:1:2026-12-15T13:00:00Z"));
        assert!(!holds(occurrence, "cron:w:2:hand:1797339600000"));
        assert_eq!(hand_marker("w", 2), "w:2:hand:");
        assert_eq!(sql(sql_hand_marker!("'w'", "2")), hand_marker("w", 2));
        assert_eq!(hand_event(true, "w", 2, 5), "cron:w:2:hand:5");
        assert_eq!(hand_event(false, "w", 2, 5), "once:w:2:hand:5");
        assert!(hand_event(false, "w", 2, 5).contains(&hand_marker("w", 2)));
        let tool = sql_tool_effect!("?1");
        assert!(holds(tool, &tool_effect(&run, "n", 2)));
        assert!(!holds(tool, &call));
        assert_eq!(tool_effect(&run, "n", 2), "tool:event:7:w:n:2");
        assert_eq!(owner_done_event("t", 4), "owner_done:t:4");
        assert_eq!(
            sql(sql_owner_done_event!("'t'", "(3 + 1)")),
            owner_done_event("t", 4)
        );
    }
}
