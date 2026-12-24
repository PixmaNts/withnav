//! The home's webhook source ([`crate::webhook`]): its offline provisioning, its owner's status
//! and stop, the admission of one of its events, and the worker that drives the runs those
//! events start. The worker drives at start (runs left queued, or claimed by a stopped process
//! once their lease expired), after each admission that stores an event, and at least once a
//! minute; never inside the request that admitted the event, and only these runs.

use std::time::Duration;

use assistant_api::web::WebhookSource;

use super::{Engine, EngineError};
use crate::admission::ParsedEvent;
use crate::store::webhook::{Outcome, Provisioned, SourceView, Stop};
use crate::webhook::{
    MAX_OCCURRED, SOURCE, kind_ref, valid_event_id, valid_verifier, valid_workflow_id,
};
use crate::workers::drive;

pub(crate) mod pause;

/// The longest the worker sleeps between two drains.
const MAX_SLEEP: Duration = Duration::from_secs(60);

/// What provisioning did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WebhookProvisioned {
    /// The source is active at `generation`, bound to the workflow; no event is admitted until
    /// the owner approves that new workflow naming this generation.
    Provisioned { generation: i64 },
    /// A source is provisioned already; replacing it must be asked for.
    Exists,
    /// The workflow already exists: an existing workflow is never modified, so it could never be
    /// approved for this generation. A fresh workflow id is needed. Nothing was changed.
    WorkflowExists,
}

/// What the owner's stop did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WebhookStop {
    /// Stopped (now or before), as it is.
    Stopped(WebhookSource),
    /// The source is at another generation than the one named.
    GenerationChanged(WebhookSource),
    /// No source is provisioned.
    Missing,
}

/// What one request to the source's endpoint came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WebhookEvent {
    /// A new event, stored with its run.
    Admitted { admission_id: i64 },
    /// The same event was admitted before: nothing new.
    Duplicate { admission_id: i64 },
    /// The id was admitted before with other fields: refused, recorded.
    Conflict,
    /// No usable credential: a wrong token, a stopped or replaced source, or a workflow not
    /// approved for it. One answer for all of them.
    Unauthorized,
    /// Not a well-formed envelope, or an id or time outside its bounds.
    Malformed,
    /// A new event that is not a data-free `webhook.wake@1`.
    Invalid(Vec<String>),
    /// The admission boundary refused for now: retry later with the same event.
    Unavailable,
}

fn source(view: SourceView) -> WebhookSource {
    WebhookSource {
        source: SOURCE.into(),
        kind: kind_ref(),
        generation: view.generation,
        workflow: view.workflow,
        state: view.state.as_str().into(),
        approved: view.approved,
        events: view.events,
    }
}

impl Engine {
    /// Provision the home's webhook source for new workflow `workflow`, with `verifier` the
    /// SHA-256 (lowercase hex) of its bearer token, which the engine never sees. With `replace`,
    /// an existing source moves to its next generation: its token and its approval admit nothing
    /// more. Called by the offline command, which the engine's writer lock keeps from running
    /// while a server holds the database, and by that server for its owner; a request's token is
    /// compared with the stored verifier at each admission, so a replacement applies at once.
    pub async fn provision_webhook(
        &self,
        workflow: &str,
        verifier: &str,
        replace: bool,
    ) -> Result<WebhookProvisioned, EngineError> {
        if !valid_workflow_id(workflow) {
            return Err(EngineError::Invalid(vec![assistant_api::web::Diagnostic {
                code: "invalid_workflow".into(),
                path: "/workflow".into(),
                step_id: None,
                message: "a workflow id is 1 to 128 visible ASCII characters".into(),
            }]));
        }
        if !valid_verifier(verifier) {
            return Err(EngineError::Store(
                "a webhook verifier is 64 lowercase hex digits".into(),
            ));
        }
        let kind = crate::webhook::kind_definition().map_err(EngineError::Store)?;
        Ok(
            match self
                .store
                .provision_webhook(workflow.to_owned(), verifier.to_owned(), replace, kind)
                .await?
            {
                Provisioned::Done { generation } => WebhookProvisioned::Provisioned { generation },
                Provisioned::Exists => WebhookProvisioned::Exists,
                Provisioned::WorkflowExists => WebhookProvisioned::WorkflowExists,
            },
        )
    }

    /// Why provisioning `workflow` would be refused now, read without writing anything: the
    /// offline command asks before it mints a token. `None` when it may go on; the provisioning
    /// itself checks again in its transaction.
    pub fn webhook_provision_refusal(
        &self,
        workflow: &str,
        replace: bool,
    ) -> Result<Option<WebhookProvisioned>, EngineError> {
        Ok(self
            .store
            .webhook_provision_refusal(workflow.to_owned(), replace)?
            .map(|refused| match refused {
                Provisioned::Exists => WebhookProvisioned::Exists,
                Provisioned::WorkflowExists => WebhookProvisioned::WorkflowExists,
                Provisioned::Done { generation } => WebhookProvisioned::Provisioned { generation },
            }))
    }

    /// The home's webhook source, if one is provisioned. A blocking read.
    pub fn webhook_source(&self) -> Result<Option<WebhookSource>, EngineError> {
        Ok(self.store.webhook_source()?.map(source))
    }

    /// The owner stops the source at `generation`: no event, not even a duplicate's
    /// acknowledgement, is admitted from then on, also after a restart. Runs already admitted
    /// go on.
    pub async fn stop_webhook(&self, generation: i64) -> Result<WebhookStop, EngineError> {
        Ok(match self.store.stop_webhook(generation).await? {
            Stop::Stopped(view) => WebhookStop::Stopped(source(view)),
            Stop::GenerationChanged(view) => WebhookStop::GenerationChanged(source(view)),
            Stop::Missing => WebhookStop::Missing,
        })
    }

    /// Admit `body`, presented with a token whose SHA-256 is `verifier`. A verifier that is not
    /// the active source's is refused before the body is read; the source's state, generation
    /// and approval are then rechecked in the admission transaction, duplicates included. An
    /// event stored wakes the webhook worker; its run is never driven here.
    pub async fn admit_webhook(
        &self,
        verifier: &str,
        body: &[u8],
    ) -> Result<WebhookEvent, EngineError> {
        let current = self.store.webhook_verifier()?;
        if !current.is_some_and(|current| crate::webhook::same_verifier(&current, verifier)) {
            return Ok(WebhookEvent::Unauthorized);
        }
        let Ok(event) = ParsedEvent::parse(body) else {
            return Ok(WebhookEvent::Malformed);
        };
        let envelope = event.envelope();
        if !valid_event_id(&envelope.id) || envelope.occurred.len() > MAX_OCCURRED {
            return Ok(WebhookEvent::Malformed);
        }
        let admitted = self
            .store
            .admit_webhook(verifier.to_owned(), event, self.clock.clone())
            .await?;
        Ok(match admitted {
            Outcome::Admitted(admission_id) => {
                // Committed: its run is queued for the worker.
                self.webhook.notify_one();
                WebhookEvent::Admitted { admission_id }
            }
            Outcome::Duplicate(admission_id) => WebhookEvent::Duplicate { admission_id },
            Outcome::Conflict => WebhookEvent::Conflict,
            Outcome::Unauthorized => WebhookEvent::Unauthorized,
            Outcome::Invalid(errors) => WebhookEvent::Invalid(errors),
            Outcome::Unavailable => WebhookEvent::Unavailable,
        })
    }

    /// Drives the runs webhook events started, those left queued or claimed by a stopped
    /// process included; returns how many finished.
    pub async fn drive_webhook(&self) -> Result<u64, EngineError> {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::WEBHOOK_SOURCES,
            &self.rules(),
            None,
            None,
        )
        .await
    }

    /// Drives the runs of webhook events, for as long as the host serves.
    pub async fn run_webhook(self) {
        loop {
            // Taken before the drain: an event admitted while it drives is driven next.
            let admitted = self.webhook.notified();
            if let Err(error) = self.drive_webhook().await {
                tracing::error!(%error, "driving the runs of webhook events failed");
            }
            let wake = self.clock.now() + MAX_SLEEP;
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = admitted => {}
            }
        }
    }
}
