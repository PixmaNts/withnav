//! Assistant runtime and its ports.
#![cfg_attr(
    not(feature = "test-support"),
    doc = "Test support is unavailable without its feature.\n\n```compile_fail\nuse assistant_engine::test_support::definition_loader::DefinitionFixtures;\n```"
)]

mod admission;
pub mod cards;
pub mod clock;
pub mod cron;
pub mod demo;
pub mod effects;
mod engine;
mod guard;
pub mod history;
pub mod kanban;
pub mod notes;
pub mod owner_done;
pub mod ports;
pub mod run;
pub mod settings;
pub mod source;
pub mod steps;
mod store;
pub mod webhook;
pub mod workers;

pub use engine::{
    ALREADY_ACTIVE, AdminKeyOutcome, AdminWrite, AttemptCallOutcome, AutoTaskCounts,
    AutoTaskLimits, AutoTaskWaitReason, Awaiting, CancelTimer, CardAnswered, CatalogueConsent,
    CheckedMission, ClaimedMission, DelegatedTask, DelegationEnd, Edit, Engine, EngineError,
    Finish, ImportOutcome, IntakeCounts, IntakeEntry, IntakeState, InvoiceSubmitted,
    MAX_ACTIVE_MISSIONS, MAX_ACTIVE_TIMERS, MAX_DEFINITION_BYTES, MAX_TIMER_MINUTES, NOT_FOUND,
    NewMission, NewTask, NewTimer, NoteRun, NoteSubmitted, PersonaAutoTaskCounts,
    PersonaAutoTaskLimits, Proposal, Quarantined, Recorded, ReplacementWrite, ReplayEventOutcome,
    ReplayEventReport, ReplayInputUnavailable, ReplayOutcome, ReplayOutputEffect,
    ReplayPartialReason, ReplayReport, ReplaySeenEffect, ReplayTaskEffect, ReplayTaskEffectKind,
    ResolvedAutoTaskLimits, RetentionSaved, Screened, StopMission, TaskEdit, TestCasesOutcome,
    TimerCreator, UNKNOWN_VERSION, WebhookEvent, WebhookProvisioned, WebhookStop, WorkflowCall,
    WorkflowCallState, WorkflowPauseAction, WorkflowPauseOutcome, local_today,
};
pub use guard::Permit;
pub use source::{ActiveSource, SourceAdmission, SourceClaim, SourceStop};
pub use store::latest_schema_version;

// Cargo's dev-derived profiles are not necessarily tests or non-production.
// Production builds must not enable test-support, regardless of profile.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
#[doc(hidden)]
pub mod test_support;
