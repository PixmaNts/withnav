//! The owner's pause and resume of any workflow, as the engine offers them to a host: a preview,
//! then a confirmation with the preview's token
//! ([`crate::store::webhook::pause`]). The host reaches them through [`Engine::preview_workflow_pause`]
//! and [`Engine::apply_workflow_pause`], which map the stored facts to the wire bodies of
//! [`assistant_api::web`]: never the signed encoding, the key or the source's verifier.

use std::sync::Arc;

use assistant_api::web::{
    PAUSE_ACKNOWLEDGEMENT, PauseControl, PauseCounts, PauseNotice, PausePersona, PauseRun,
    PauseSource, PauseWorkflow, PreviewToken, RESUME_ACKNOWLEDGEMENT, WorkflowPauseApplied,
    WorkflowPausePreview,
};

use super::super::{Engine, EngineError};
use crate::store::webhook::pause::{
    Blocker, Confirmed, PauseAction, PauseKey, PausePreview, RunClass, Warning, parse_token,
};
use crate::webhook::valid_workflow_id;

/// The transition the owner previews or confirms.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkflowPauseAction {
    Pause,
    Resume,
}

impl WorkflowPauseAction {
    fn internal(self) -> PauseAction {
        match self {
            Self::Pause => PauseAction::Pause,
            Self::Resume => PauseAction::Resume,
        }
    }

    /// The `acknowledge` value a confirmation of this action must carry.
    pub fn acknowledgement(self) -> &'static str {
        match self {
            Self::Pause => PAUSE_ACKNOWLEDGEMENT,
            Self::Resume => RESUME_ACKNOWLEDGEMENT,
        }
    }
}

/// What the owner's confirmation came to, as the host answers it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowPauseOutcome {
    /// Committed.
    Applied(WorkflowPauseApplied),
    /// Nothing written: the facts read now are not those the token signed. The fresh preview,
    /// with its blockers and no token when the transition is refused now.
    Stale(Box<WorkflowPausePreview>),
    /// Nothing written: no such workflow (or not a workflow id).
    Missing,
    /// Nothing read or written: not 64 lowercase hex digits.
    MalformedToken,
}

/// What a confirmation came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PauseConfirmed {
    /// Committed at this control revision.
    Applied { revision: i64 },
    /// The observed facts changed since the token's preview, or the token was signed for another
    /// workflow, action or engine run: nothing written; a fresh preview to show instead, with
    /// its blockers and no token when the transition is refused now.
    Stale(Box<PausePreview>),
    /// Not a token or not a workflow id: nothing read or written.
    Rejected,
}

/// Why a pause operation cannot run on this engine: it found no random source when it opened.
/// Everything else in the engine works; pauses are refused rather than signed with a weak key.
const NO_KEY: &str = "workflow pause is unavailable: no random source when the engine opened";

impl Engine {
    fn pause_key(&self) -> Result<&Arc<PauseKey>, EngineError> {
        self.pause_key
            .as_ref()
            .ok_or_else(|| EngineError::Store(NO_KEY.into()))
    }

    /// What pausing or resuming `workflow` would do now, and the token that confirms exactly
    /// that. A blocking read in one snapshot.
    pub(crate) fn workflow_pause_preview(
        &self,
        workflow: &str,
        action: PauseAction,
    ) -> Result<PausePreview, EngineError> {
        if !valid_workflow_id(workflow) {
            return Err(EngineError::Invalid(vec![assistant_api::web::Diagnostic {
                code: "invalid_workflow".into(),
                path: "/workflow".into(),
                step_id: None,
                message: "a workflow id is 1 to 128 visible ASCII characters".into(),
            }]));
        }
        let key = self.pause_key()?;
        let cutoff = match action {
            PauseAction::Pause => None,
            PauseAction::Resume => Some(self.clock_now_ms()?),
        };
        Ok(self.store.workflow_pause_preview(
            workflow,
            action,
            key,
            cutoff,
            Arc::clone(&self.cron_handled),
        )?)
    }

    /// Applies the transition `token` previewed, if the facts it signed are still those the
    /// writer reads. A resume wakes every worker that may now have work once committed; each
    /// worker also wakes at start and every minute, so a lost wake only delays the backlog.
    pub(crate) async fn confirm_workflow_pause(
        &self,
        workflow: &str,
        action: PauseAction,
        token: &str,
    ) -> Result<PauseConfirmed, EngineError> {
        let Some(tag) = parse_token(token) else {
            return Ok(PauseConfirmed::Rejected);
        };
        if !valid_workflow_id(workflow) {
            return Ok(PauseConfirmed::Rejected);
        }
        let key = Arc::clone(self.pause_key()?);
        let cutoff = match action {
            PauseAction::Pause => None,
            PauseAction::Resume => Some(self.clock_now_ms()?),
        };
        let confirmed = self
            .store
            .confirm_workflow_pause(
                workflow.to_owned(),
                action,
                tag,
                key,
                cutoff,
                Arc::clone(&self.cron_handled),
            )
            .await?;
        Ok(match confirmed {
            Confirmed::Applied { revision } => {
                if action == PauseAction::Resume {
                    self.answers.notify_one();
                    self.owner_done.notify_one();
                    self.clocks.notify_one();
                    self.crons.notify_one();
                    self.cron_drive.notify_one();
                    self.webhook.notify_one();
                }
                PauseConfirmed::Applied { revision }
            }
            Confirmed::Stale(preview) => PauseConfirmed::Stale(preview),
        })
    }

    /// What pausing or resuming `workflow` would do now, as the owner's preview shows it; `None`
    /// when no such workflow exists (or `workflow` is not a workflow id). A blocking read.
    pub fn preview_workflow_pause(
        &self,
        workflow: &str,
        action: WorkflowPauseAction,
    ) -> Result<Option<WorkflowPausePreview>, EngineError> {
        if !valid_workflow_id(workflow) {
            return Ok(None);
        }
        Ok(wire(
            self.workflow_pause_preview(workflow, action.internal())?,
        ))
    }

    /// Confirms the transition `token` previewed; see [`WorkflowPauseOutcome`].
    pub async fn apply_workflow_pause(
        &self,
        workflow: &str,
        action: WorkflowPauseAction,
        token: &str,
    ) -> Result<WorkflowPauseOutcome, EngineError> {
        if parse_token(token).is_none() {
            return Ok(WorkflowPauseOutcome::MalformedToken);
        }
        if !valid_workflow_id(workflow) {
            return Ok(WorkflowPauseOutcome::Missing);
        }
        Ok(
            match self
                .confirm_workflow_pause(workflow, action.internal(), token)
                .await?
            {
                PauseConfirmed::Applied { revision } => {
                    WorkflowPauseOutcome::Applied(WorkflowPauseApplied {
                        revision: revision.to_string(),
                        paused: action == WorkflowPauseAction::Pause,
                    })
                }
                PauseConfirmed::Stale(preview) => match wire(*preview) {
                    Some(preview) => WorkflowPauseOutcome::Stale(Box::new(preview)),
                    None => WorkflowPauseOutcome::Missing,
                },
                // Both checks above already passed.
                PauseConfirmed::Rejected => WorkflowPauseOutcome::MalformedToken,
            },
        )
    }
}

fn notice(code: &str, runs: Option<i64>) -> PauseNotice {
    PauseNotice {
        code: code.into(),
        runs,
    }
}

fn blocker(blocker: &Blocker) -> Option<PauseNotice> {
    Some(match blocker {
        // Answered as a missing workflow, never shown.
        Blocker::WorkflowMissing => return None,
        Blocker::WorkflowNotEnabled => notice("workflow_not_enabled", None),
        Blocker::NoActiveVersion => notice("no_active_version", None),
        Blocker::VersionDrift { runs } => notice("version_drift", Some(*runs)),
        Blocker::AlreadyPaused => notice("already_paused", None),
        Blocker::NotPaused => notice("not_paused", None),
        Blocker::PersonaUnavailable => notice("persona_unavailable", None),
        Blocker::BacklogOverLimit { total, .. } => notice("backlog_over_limit", Some(*total)),
        Blocker::RevisionExhausted => notice("revision_exhausted", None),
    })
}

fn warning(warning: &Warning) -> PauseNotice {
    match warning {
        Warning::StartedMayContinue { runs } => notice("started_may_continue", Some(*runs)),
        Warning::LegacyHeldNotDelivered { runs } => {
            notice("legacy_held_not_delivered", Some(*runs))
        }
        Warning::QueuedRuns { runs } => notice("queued_runs", Some(*runs)),
        Warning::CancelRequested { runs } => notice("cancel_requested", Some(*runs)),
        Warning::SourceStopped => notice("source_stopped", None),
        Warning::SourceNotBound => notice("source_not_bound", None),
        Warning::PersonaUnavailable => notice("persona_unavailable", None),
        Warning::RuntimeChecksApply => notice("runtime_checks_apply", None),
    }
}

/// The wire body of a preview; `None` when its workflow does not exist.
fn wire(preview: PausePreview) -> Option<WorkflowPausePreview> {
    let PausePreview { snapshot: s, token } = preview;
    let workflow = s.workflow?;
    let action = match s.action {
        PauseAction::Pause => WorkflowPauseAction::Pause,
        PauseAction::Resume => WorkflowPauseAction::Resume,
    };
    Some(WorkflowPausePreview {
        action: match action {
            WorkflowPauseAction::Pause => "pause",
            WorkflowPauseAction::Resume => "resume",
        }
        .into(),
        workflow: PauseWorkflow {
            id: workflow.id,
            state: workflow.state,
            mode: workflow.mode,
            active_version: workflow.active_version.map(|v| v.to_string()),
        },
        persona: s.persona.map(|p| PausePersona {
            id: p.id,
            exists: p.exists,
            state: p.state,
        }),
        source: s.source.map(|source| PauseSource {
            state: source.state.as_str().into(),
            generation: source.generation.to_string(),
            target_matches: source.target_matches,
            approved: source.approved,
        }),
        control: PauseControl {
            paused: s.control.paused,
            revision: s.control.revision.to_string(),
            watermark: s.control.watermark.to_string(),
        },
        counts: PauseCounts {
            total: s.counts.total,
            legacy_held: s.counts.legacy_held,
            queued: s.counts.queued,
            started: s.counts.started,
            cancel_requested: s.counts.cancel_requested,
        },
        limit: s.limit,
        complete: i64::try_from(s.runs.len()).ok() == Some(s.counts.total),
        runs: s
            .runs
            .into_iter()
            .map(|run| PauseRun {
                id: run.id,
                sequence: run.sequence.to_string(),
                version: run.version.map(|v| v.to_string()),
                class: match run.class {
                    RunClass::LegacyHeld => "legacy_held",
                    RunClass::Queued => "queued",
                    RunClass::Started => "started",
                }
                .into(),
                cancel_requested: run.cancel_requested,
                claim_generation: run.claim_generation.to_string(),
            })
            .collect(),
        sentences: s.sentences,
        clock_once: s.clock_once,
        cron_occurrences: s.cron_occurrences,
        cron_skipped: s.cron_skipped,
        blockers: s.blockers.iter().filter_map(blocker).collect(),
        warnings: s.warnings.iter().map(warning).collect(),
        acknowledge: action.acknowledgement().into(),
        preview_token: token.map(PreviewToken),
    })
}
