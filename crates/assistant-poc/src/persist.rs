//! Wiring between the server state and `assistant-poc-store`: what is saved, how it is restored,
//! and how a failed save is undone so that memory never runs ahead of the file.

use std::collections::{HashMap, HashSet};

use assistant_poc_store::{Approved, Snapshot, Store, StoredWorkflow};

use crate::{AppState, ServerState, Workflow, engine, mail};

/// The durable part of the state as it was before a mutation, put back if saving fails.
pub struct Checkpoint {
    app: AppState,
    processed: HashSet<(u64, String)>,
    revisions: HashMap<String, u64>,
    latest_approved: Option<(String, u64)>,
}

impl ServerState {
    /// Rebuilds the state saved in `store`. Stored workflows and classifications are validated again,
    /// so a hand-edited file cannot activate a workflow that approval would have refused.
    pub fn restore(store: Store, model_configured: bool) -> Result<Self, String> {
        let snapshot = store.load().map_err(|e| e.to_string())?;
        let mut workflows = Vec::with_capacity(snapshot.workflows.len());
        let mut revisions = HashMap::new();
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
            workflows.push(workflow);
        }
        let mails = snapshot
            .mails
            .into_iter()
            .map(mail::MailResult::from_stored)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            app: AppState {
                workflows,
                outbox: snapshot.notifications,
                tasks: snapshot.tasks,
                trace: snapshot.trace,
                model_configured,
                mails,
            },
            generation: snapshot.generation,
            pending: None,
            processed: snapshot.processed.into_iter().collect(),
            revisions,
            latest_approved: snapshot.latest_approved.map(|a| (a.kind, a.revision)),
            store: Some(store),
        })
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            app: self.app.clone(),
            processed: self.processed.clone(),
            revisions: self.revisions.clone(),
            latest_approved: self.latest_approved.clone(),
        }
    }

    /// Saves the current state. On failure the state goes back to `checkpoint`, and the returned
    /// message is meant for the page.
    pub fn persist(&mut self, checkpoint: Checkpoint) -> Result<(), String> {
        let snapshot = self.snapshot();
        let Some(store) = self.store.as_mut() else {
            return Ok(());
        };
        if let Err(error) = store.save(&snapshot) {
            self.app = checkpoint.app;
            self.processed = checkpoint.processed;
            self.revisions = checkpoint.revisions;
            self.latest_approved = checkpoint.latest_approved;
            return Err(format!(
                "L'état n'a pas pu être enregistré ; l'action est annulée : {error}"
            ));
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
                .workflows
                .iter()
                .map(|workflow| StoredWorkflow {
                    kind: workflow.kind.clone(),
                    revision: self.revisions.get(&workflow.kind).copied().unwrap_or(0),
                    definition: serde_json::to_value(workflow).expect("workflow is serializable"),
                })
                .collect(),
            mails: self
                .app
                .mails
                .iter()
                .map(mail::MailResult::to_stored)
                .collect(),
            processed,
            tasks: self.app.tasks.clone(),
            notifications: self.app.outbox.clone(),
            trace: self.app.trace.clone(),
        }
    }
}
