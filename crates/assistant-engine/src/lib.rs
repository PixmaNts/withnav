//! Assistant runtime and its ports.
#![cfg_attr(
    not(feature = "test-support"),
    doc = "Test support is unavailable without its feature.\n\n```compile_fail\nuse assistant_engine::test_support::definition_loader::DefinitionFixtures;\n```"
)]

mod admission;
pub mod clock;
pub mod cron;
mod engine;
pub mod extensions;
mod guard;
pub mod history;
mod ids;
pub mod kanban;
pub mod notes;
pub mod owner_done;
pub mod ports;
mod refusal;
mod run;
pub mod run_questions;
pub mod settings;
pub mod source;
pub mod steps;
mod store;
pub mod webhook;
pub mod workers;

pub use engine::{
    ALREADY_ACTIVE, ASK_AGAIN, AdminKeyOutcome, AdminWrite, AgentEnd, AgentStart, AgentTask,
    AttemptCallOutcome, AutoTaskCounts, AutoTaskLimits, AutoTaskWaitReason, CancelReminder,
    CatalogueConsent, ChangeKept, CheckedScheduledTask, ClaimedScheduledTask, DelegatedTask,
    DelegationEnd, Edit, Engine, EngineError, Finish, HandStart, KeepDisplay, MAX_ACTIVE_REMINDERS,
    MAX_ACTIVE_SCHEDULED_TASKS, MAX_DEFINITION_BYTES, MAX_KEPT, MAX_REMINDER_MINUTES, NOT_FOUND,
    NamedUse, NewReminder, NewScheduledTask, NewTask, NoteRun, NoteSubmitted, Offered,
    PersonaAutoTaskCounts, PersonaAutoTaskLimits, PersonaResumed, PersonaRetired, PersonaUse,
    Proposal, QuestionAnswered, ReminderCreator, ReplacementWrite, ReplayInputUnavailable,
    ReplayOutcome, ResolvedAutoTaskLimits, RestoreSettled, RestoredHome, RetentionSaved, Rhythm,
    RunCancelOutcome, StopScheduledTask, TaskEdit, TestCasesOutcome, UNKNOWN_VERSION, WebhookEvent,
    WebhookProvisioned, WebhookStop, WorkflowCall, WorkflowCallState, WorkflowRetirementAction,
    WorkflowRetirementOutcome, local_today,
};
pub use guard::Permit;
pub use refusal::{NoteReason, Refusal};
pub use run_questions::QUESTION_LIFETIME;
pub use source::{ActiveSource, SourceAdmission, SourceClaim, SourceStop};
pub use store::{Outgoing, Posted, Sending};
pub use store::{SCHEMA_VERSION, unfinished_run_states};

// Cargo's dev-derived profiles are not necessarily tests or non-production.
// Production builds must not enable test-support, regardless of profile.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
#[doc(hidden)]
pub mod test_support;
