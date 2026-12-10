//! Wiring between the server state and `assistant-poc-store`: what is saved, how it is restored,
//! how a failed save is undone so that memory never runs ahead of the file, and which time-stamped
//! events each change adds to the log the morning digest reads.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use assistant_poc_store::{Approved, Event, Message, Role, Snapshot, Store, StoredWorkflow, Times};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::{AppState, ServerState, Workflow, engine, mail};

/// The durable part of the state as it was before a mutation, put back if saving fails.
pub struct Checkpoint {
    app: AppState,
    processed: HashSet<(u64, String)>,
    latest_approved: Option<(String, u64)>,
}

impl ServerState {
    /// Rebuilds the state saved in `store`. Stored workflows and classifications are validated again,
    /// so a hand-edited file cannot activate a workflow that approval would have refused.
    pub fn restore(store: Store, model_configured: bool) -> Result<Self, String> {
        let snapshot = store.load().map_err(|e| e.to_string())?;
        let mut workflows = Vec::with_capacity(snapshot.workflows.len());
        let mut revisions = HashMap::new();
        let mut disabled = BTreeSet::new();
        for stored in snapshot.workflows {
            let workflow: Workflow = serde_json::from_value(stored.definition)
                .map_err(|e| format!("stored workflow {}: {e}", stored.kind))?;
            let errors = engine::validate(&workflow);
            if !errors.is_empty() || workflow.kind != stored.kind {
                return Err(format!(
                    "stored workflow {} is invalid: {}",
                    stored.kind,
                    errors.join("; ")
                ));
            }
            revisions.insert(workflow.kind.clone(), stored.revision);
            if !stored.enabled {
                disabled.insert(workflow.kind.clone());
            }
            workflows.push(workflow);
        }
        let mails = snapshot
            .mails
            .into_iter()
            .map(mail::MailResult::from_stored)
            .collect::<Result<Vec<_>, _>>()?;
        let events = store.events_in_log_order().map_err(|e| e.to_string())?;
        let untracked_mails = store.untracked_mails().map_err(|e| e.to_string())?;
        let mut state = Self {
            app: AppState {
                engine: engine::State {
                    workflows,
                    outbox: snapshot.notifications,
                    tasks: snapshot.tasks,
                    trace: snapshot.trace,
                    disabled,
                },
                model_configured,
                mails,
                times: Times::default(),
                revisions,
            },
            generation: snapshot.generation,
            pending: None,
            superseded: Default::default(),
            invalid: Default::default(),
            processed: snapshot.processed.into_iter().collect(),
            latest_approved: snapshot.latest_approved.map(|a| (a.kind, a.revision)),
            store: Some(store),
            clock: Arc::new(OffsetDateTime::now_utc),
        };
        state.app.times = Times::from_log(&events, state.app.engine.outbox.len(), untracked_mails);
        Ok(state)
    }

    /// Appends a conversation message stamped with the clock's current time; the message is for
    /// the page if the write fails. Without a store (tests only) nothing is kept.
    pub fn say(&self, role: Role, text: &str, proposal_id: Option<u64>) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let message = Message {
            at_ms: unix_ms((self.clock)()),
            role,
            text: text.to_owned(),
            proposal_id,
        };
        store
            .append_message(&message)
            .map_err(|error| format!("Le message n'a pas pu être enregistré : {error}"))
    }

    /// The assistant's message presenting proposal `id`, written with `id` as the last proposal
    /// id handed out (see [`assistant_poc_store::Store::append_proposal_message`]), so that a
    /// restart never hands the same id out again.
    pub fn say_proposal(&self, text: &str, id: u64) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let message = Message {
            at_ms: unix_ms((self.clock)()),
            role: Role::Assistant,
            text: text.to_owned(),
            proposal_id: Some(id),
        };
        store
            .append_proposal_message(&message, id)
            .map_err(|error| format!("Le message n'a pas pu être enregistré : {error}"))
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            app: self.app.clone(),
            processed: self.processed.clone(),
            latest_approved: self.latest_approved.clone(),
        }
    }

    /// Saves the current state and logs, in the same transaction, what changed since `checkpoint`
    /// (tasks opened or closed, notifications) plus `extra` events, all stamped with the clock's
    /// current time and tagged with `source` (`manual`, `mail`, `replay`, `approval`, `owner`).
    /// On failure the state goes back to `checkpoint`, no event is logged, and the returned
    /// message is meant for the page.
    pub fn persist(
        &mut self,
        checkpoint: Checkpoint,
        source: &str,
        extra: Vec<(&str, Value)>,
    ) -> Result<(), String> {
        let snapshot = self.snapshot();
        let at_ms = unix_ms((self.clock)());
        let mut changes = extra;
        changes.extend(changes_since(&checkpoint.app, &self.app));
        let events: Vec<Event> = changes
            .into_iter()
            .map(|(kind, mut data)| {
                data["source"] = json!(source);
                Event {
                    at_ms,
                    kind: kind.to_owned(),
                    data,
                }
            })
            .collect();
        let Some(store) = self.store.as_mut() else {
            return Ok(());
        };
        if let Err(error) = store.save(&snapshot, &events) {
            self.app = checkpoint.app;
            self.processed = checkpoint.processed;
            self.latest_approved = checkpoint.latest_approved;
            return Err(format!(
                "L'état n'a pas pu être enregistré ; l'action est annulée : {error}"
            ));
        }
        // Only what the file now holds gets a time.
        for event in &events {
            self.app.times.record(event, None);
        }
        Ok(())
    }

    fn snapshot(&self) -> Snapshot {
        let mut processed: Vec<_> = self.processed.iter().cloned().collect();
        processed.sort();
        Snapshot {
            generation: self.generation,
            latest_approved: self
                .latest_approved
                .clone()
                .map(|(kind, revision)| Approved { kind, revision }),
            workflows: self
                .app
                .engine
                .workflows
                .iter()
                .map(|workflow| StoredWorkflow {
                    kind: workflow.kind.clone(),
                    revision: self.app.revision(&workflow.kind),
                    definition: serde_json::to_value(workflow).expect("workflow is serializable"),
                    enabled: engine::is_enabled(&self.app.engine, &workflow.kind),
                })
                .collect(),
            mails: self
                .app
                .mails
                .iter()
                .map(mail::MailResult::to_stored)
                .collect(),
            processed,
            tasks: self.app.engine.tasks.clone(),
            notifications: self.app.engine.outbox.clone(),
            trace: self.app.engine.trace.clone(),
        }
    }
}

/// Milliseconds since the Unix epoch, as the event log keeps time.
pub fn unix_ms(time: OffsetDateTime) -> i64 {
    i64::try_from(time.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

/// The events that describe going from `before` to `after`: tasks and notifications are only ever
/// appended, so a positional comparison is exact. A task goes from open to done (a workflow or the
/// owner) and back to open (the owner only); only a change of status is logged, so asking again
/// for the status a task already has logs nothing.
fn changes_since(before: &AppState, after: &AppState) -> Vec<(&'static str, Value)> {
    let task = |t: &Value| {
        json!({"task_id": t["id"], "title": t["title"], "vendor": t.get("vendor"),
            "amount": t.get("amount"), "currency": t.get("currency")})
    };
    let mut out = Vec::new();
    for (index, now) in after.engine.tasks.iter().enumerate() {
        let was = before.engine.tasks.get(index);
        if was.is_none() {
            out.push(("task_opened", task(now)));
        }
        if now["status"] == "done" && was.is_none_or(|t| t["status"] != "done") {
            out.push(("task_closed", task(now)));
        }
        if now["status"] != "done" && was.is_some_and(|t| t["status"] == "done") {
            out.push(("task_reopened", task(now)));
        }
    }
    // The position tells identical notifications apart when their times are read back.
    for (position, notification) in after
        .engine
        .outbox
        .iter()
        .enumerate()
        .skip(before.engine.outbox.len())
    {
        out.push((
            "notification",
            json!({"owner": notification["owner"], "text": notification["text"],
                "position": position}),
        ));
    }
    out
}
