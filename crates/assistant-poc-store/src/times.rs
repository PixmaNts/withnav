//! When tasks were opened and closed, notifications sent, mails read and workflows run, as the
//! event log recorded it, projected onto the state the server serves. Nothing here is ever guessed.
//!
//! The log only covers what happened after it started (see [`crate::Store::tracking_since_ms`]).
//! A task or notification saved before has no event and gets `null`. A mail that may have been
//! read before (see [`crate::Store::untracked_mails`]) gets a `null` first read time and number of
//! reads, even once read again, because the reads before the log are unknown; its latest logged
//! read, if any, is still shown.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::Event;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Reads {
    first_ms: i64,
    last_ms: i64,
    count: u64,
}

/// The logged times, keyed by what the server identifies each entry by: a task by its id (tasks
/// are only appended and numbered by position, so an id is never reused), a notification by its
/// position (identical notifications are distinct entries), a mail by its de-duplication identity.
#[derive(Clone, Debug, Default)]
pub struct Times {
    task_opened: HashMap<String, i64>,
    task_closed: HashMap<String, i64>,
    sent: BTreeMap<usize, i64>,
    reads: HashMap<String, Reads>,
    /// Mails that may have been read before the log started.
    untracked: HashSet<String>,
    /// Logged runs per workflow revision: `(latest in recording order, count)`. A revision is
    /// the proposal id a workflow was approved under, unique across kinds, unlike workflow ids.
    runs: HashMap<u64, (i64, u64)>,
}

impl Times {
    /// Rebuilds the times from the whole log, in the order events were recorded
    /// ([`crate::Store::events_in_log_order`]), for a state holding `outbox_len` notifications.
    ///
    /// Notification events logged since positions were recorded carry theirs. Older ones are
    /// matched by recording order: notifications are only appended, each in the same transaction
    /// as its event, so the last `n` notifications are the `n` logged ones, in that order. A log
    /// that does not fit (more events than notifications) leaves those notifications without a
    /// time rather than giving one a time that is not its own.
    pub fn from_log(events: &[Event], outbox_len: usize, untracked: HashSet<String>) -> Self {
        let mut times = Self {
            untracked,
            ..Self::default()
        };
        let logged = events.iter().filter(|e| e.kind == "notification").count();
        let first_logged = outbox_len.checked_sub(logged);
        let mut nth = 0;
        for event in events {
            let fallback = if event.kind == "notification" {
                nth += 1;
                first_logged.map(|first| first + nth - 1)
            } else {
                None
            };
            times.record(event, fallback);
        }
        times
    }

    /// Takes in one event just saved. `fallback_position` places a notification event that does
    /// not carry its position.
    pub fn record(&mut self, event: &Event, fallback_position: Option<usize>) {
        let at = event.at_ms;
        let data = &event.data;
        match event.kind.as_str() {
            "task_opened" | "task_closed" | "task_reopened" => {
                let Some(id) = data["task_id"].as_str() else {
                    return;
                };
                let id = id.to_owned();
                match event.kind.as_str() {
                    // A task is created once; keep the first time if a log repeats it.
                    "task_opened" => {
                        self.task_opened.entry(id).or_insert(at);
                    }
                    // The owner can close a task, reopen it and close it again: the latest close
                    // in recording order is the one that holds, even if the clock went back.
                    "task_closed" => {
                        self.task_closed.insert(id, at);
                    }
                    _ => {
                        self.task_closed.remove(&id);
                    }
                }
            }
            "notification" => {
                let position = data["position"]
                    .as_u64()
                    .and_then(|p| usize::try_from(p).ok())
                    .or(fallback_position);
                if let Some(position) = position {
                    self.sent.entry(position).or_insert(at);
                }
            }
            "workflow_run" => {
                let Some(revision) = data["revision"].as_u64() else {
                    return;
                };
                let entry = self.runs.entry(revision).or_insert((at, 0));
                // Recording order, not time: the latest logged run, even if the clock went back.
                entry.0 = at;
                entry.1 += 1;
            }
            "mail_read" => {
                let Some(id) = data["message_id"].as_str().filter(|id| !id.is_empty()) else {
                    return;
                };
                self.reads
                    .entry(id.to_owned())
                    // Events arrive in recording order: the first one stays the first read and
                    // each later one becomes the latest, even if the clock was set back between.
                    .and_modify(|r| {
                        r.last_ms = at;
                        r.count += 1;
                    })
                    .or_insert(Reads {
                        first_ms: at,
                        last_ms: at,
                        count: 1,
                    });
            }
            _ => {}
        }
    }

    /// Adds `created_at` and `closed_at` to each task, `sent_at` to each notification, and
    /// `first_read_at`, `last_read_at`, `read_count` and `read_history_complete` to each mail, and
    /// `last_run_at` and `run_count` to each workflow of `view`, the served state, whose mails
    /// have the identities `mail_ids` and whose workflows the revisions `revisions`, in order.
    /// `closed_at` is set only on a task that is done.
    pub fn annotate(&self, view: &mut Value, mail_ids: &[&str], revisions: &[u64]) {
        let time = |ms: Option<&i64>| ms.map_or(Value::Null, |ms| json!(rfc3339(*ms)));
        if let Some(tasks) = view["tasks"].as_array_mut() {
            for task in tasks {
                let id = task["id"].as_str().unwrap_or_default().to_owned();
                let done = task["status"] == "done";
                task["created_at"] = time(self.task_opened.get(&id));
                task["closed_at"] = time(self.task_closed.get(&id).filter(|_| done));
            }
        }
        if let Some(workflows) = view["workflows"].as_array_mut() {
            for (revision, workflow) in revisions.iter().zip(workflows) {
                let runs = self.runs.get(revision);
                workflow["last_run_at"] = time(runs.map(|r| &r.0));
                workflow["run_count"] = json!(runs.map_or(0, |r| r.1));
            }
        }
        if let Some(outbox) = view["outbox"].as_array_mut() {
            for (position, notification) in outbox.iter_mut().enumerate() {
                notification["sent_at"] = time(self.sent.get(&position));
            }
        }
        if let Some(mails) = view["mails"].as_array_mut() {
            for (id, row) in mail_ids.iter().zip(mails) {
                let reads = self.reads.get(*id);
                let complete = !id.is_empty() && !self.untracked.contains(*id);
                let known = reads.filter(|_| complete);
                row["first_read_at"] = time(known.map(|r| &r.first_ms));
                row["last_read_at"] = time(reads.map(|r| &r.last_ms));
                row["read_count"] = known.map_or(Value::Null, |r| json!(r.count));
                row["read_history_complete"] = json!(complete);
            }
        }
    }
}

/// RFC 3339 UTC text of a time in milliseconds since the Unix epoch.
fn rfc3339(ms: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_else(|| ms.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at_ms: i64, kind: &str, data: Value) -> Event {
        Event {
            at_ms,
            kind: kind.into(),
            data,
        }
    }

    fn view(outbox: usize) -> Value {
        json!({"tasks": [], "outbox": vec![json!({"text": "n"}); outbox], "mails": []})
    }

    fn sent(times: &Times, outbox: usize) -> Vec<Value> {
        let mut view = view(outbox);
        times.annotate(&mut view, &[], &[]);
        view["outbox"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["sent_at"].clone())
            .collect()
    }

    #[test]
    fn notifications_without_positions_are_matched_from_the_end() {
        // One notification from before the log, then two identical logged ones, the first logged
        // before positions were recorded.
        let events = [
            event(1_000, "notification", json!({"text": "n"})),
            event(2_000, "notification", json!({"text": "n", "position": 2})),
        ];
        let times = Times::from_log(&events, 3, HashSet::new());
        assert_eq!(
            sent(&times, 3),
            [
                Value::Null,
                json!("1970-01-01T00:00:01Z"),
                json!("1970-01-01T00:00:02Z")
            ]
        );
    }

    #[test]
    fn notifications_follow_recording_order_when_the_clock_went_back() {
        // Two identical notifications without positions; the clock was set back between them.
        // Recording order, not time, says which is which.
        let events = [
            event(9_000, "notification", json!({"text": "n"})),
            event(4_000, "notification", json!({"text": "n"})),
        ];
        let times = Times::from_log(&events, 2, HashSet::new());
        assert_eq!(
            sent(&times, 2),
            [json!("1970-01-01T00:00:09Z"), json!("1970-01-01T00:00:04Z")]
        );
    }

    #[test]
    fn a_log_longer_than_the_outbox_times_nothing_it_cannot_place() {
        let events = [
            event(1_000, "notification", json!({"text": "n"})),
            event(2_000, "notification", json!({"text": "n"})),
        ];
        let times = Times::from_log(&events, 1, HashSet::new());
        assert_eq!(sent(&times, 1), [Value::Null]);
    }

    #[test]
    fn closed_at_only_on_done_tasks_and_unknown_tasks_stay_null() {
        let events = [
            event(1_000, "task_opened", json!({"task_id": "task-2"})),
            event(2_000, "task_closed", json!({"task_id": "task-1"})),
            event(3_000, "task_closed", json!({"task_id": "task-2"})),
        ];
        let times = Times::from_log(&events, 0, HashSet::new());
        let mut view = json!({"tasks": [
            {"id": "task-1", "status": "open"}, {"id": "task-2", "status": "done"}]});
        times.annotate(&mut view, &[], &[]);
        assert_eq!(view["tasks"][0]["created_at"], Value::Null);
        assert_eq!(view["tasks"][0]["closed_at"], Value::Null);
        assert_eq!(view["tasks"][1]["created_at"], "1970-01-01T00:00:01Z");
        assert_eq!(view["tasks"][1]["closed_at"], "1970-01-01T00:00:03Z");
    }

    #[test]
    fn the_latest_close_in_recording_order_holds_and_a_reopen_clears_it() {
        let closed = |events: &[Event], status: &str| {
            let times = Times::from_log(events, 0, HashSet::new());
            let mut view = json!({"tasks": [{"id": "task-1", "status": status}]});
            times.annotate(&mut view, &[], &[]);
            view["tasks"][0]["closed_at"].clone()
        };
        let mut events = vec![
            event(1_000, "task_opened", json!({"task_id": "task-1"})),
            event(2_000, "task_closed", json!({"task_id": "task-1"})),
            event(3_000, "task_reopened", json!({"task_id": "task-1"})),
        ];
        assert_eq!(closed(&events, "open"), Value::Null);
        // Closed again with the clock set back: still the latest close.
        events.push(event(1_500, "task_closed", json!({"task_id": "task-1"})));
        assert_eq!(closed(&events, "done"), "1970-01-01T00:00:01.5Z");
        events.push(event(4_000, "task_reopened", json!({"task_id": "task-1"})));
        assert_eq!(closed(&events, "open"), Value::Null);
        // A task closed before the log, reopened then closed after it.
        let late = [
            event(5_000, "task_reopened", json!({"task_id": "task-1"})),
            event(6_000, "task_closed", json!({"task_id": "task-1"})),
        ];
        assert_eq!(closed(&late, "done"), "1970-01-01T00:00:06Z");
    }

    #[test]
    fn workflow_runs_are_counted_per_revision_in_recording_order() {
        let events = [
            event(
                5_000,
                "workflow_run",
                json!({"kind": "mail", "revision": 3}),
            ),
            event(
                2_000,
                "workflow_run",
                json!({"kind": "mail", "revision": 3}),
            ),
            event(
                9_000,
                "workflow_run",
                json!({"kind": "invoice", "revision": 4}),
            ),
            event(9_500, "workflow_run", json!({"kind": "mail"})),
        ];
        let times = Times::from_log(&events, 0, HashSet::new());
        // The same id twice (ids are not unique), and a revision never run.
        let mut view = json!({"workflows": [{"id": "w"}, {"id": "w"}, {"id": "x"}]});
        times.annotate(&mut view, &[], &[3, 4, 7]);
        assert_eq!(view["workflows"][0]["last_run_at"], "1970-01-01T00:00:02Z");
        assert_eq!(view["workflows"][0]["run_count"], 2);
        assert_eq!(view["workflows"][1]["last_run_at"], "1970-01-01T00:00:09Z");
        assert_eq!(view["workflows"][1]["run_count"], 1);
        assert_eq!(view["workflows"][2]["last_run_at"], Value::Null);
        assert_eq!(view["workflows"][2]["run_count"], 0);
    }

    #[test]
    fn untracked_mails_never_get_a_first_read_or_count() {
        let events = [
            event(1_000, "mail_read", json!({"message_id": "old"})),
            event(2_000, "mail_read", json!({"message_id": "new"})),
            event(3_000, "mail_read", json!({"message_id": "old"})),
        ];
        let times = Times::from_log(&events, 0, ["old".to_string()].into());
        let mut view = json!({"mails": [{}, {}, {}]});
        times.annotate(&mut view, &["old", "new", ""], &[]);
        let mails = view["mails"].as_array().unwrap();
        assert_eq!(
            mails[0],
            json!({"first_read_at": null, "last_read_at": "1970-01-01T00:00:03Z",
                "read_count": null, "read_history_complete": false})
        );
        assert_eq!(
            mails[1],
            json!({"first_read_at": "1970-01-01T00:00:02Z",
                "last_read_at": "1970-01-01T00:00:02Z", "read_count": 1,
                "read_history_complete": true})
        );
        assert_eq!(
            mails[2],
            json!({"first_read_at": null, "last_read_at": null, "read_count": null,
                "read_history_complete": false})
        );
    }

    #[test]
    fn mail_reads_follow_recording_order_when_the_clock_went_back() {
        let events = [
            event(9_000, "mail_read", json!({"message_id": "m"})),
            event(4_000, "mail_read", json!({"message_id": "m"})),
        ];
        let times = Times::from_log(&events, 0, HashSet::new());
        let mut view = json!({"mails": [{}]});
        times.annotate(&mut view, &["m"], &[]);
        assert_eq!(view["mails"][0]["first_read_at"], "1970-01-01T00:00:09Z");
        assert_eq!(view["mails"][0]["last_read_at"], "1970-01-01T00:00:04Z");
        assert_eq!(view["mails"][0]["read_count"], 2);
    }
}
