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
pub mod extensions;
mod guard;
pub mod history;
mod ids;
pub mod kanban;
pub mod notes;
pub mod owner_done;
pub mod ports;
mod refusal;
pub mod run;
pub mod settings;
pub mod source;
pub mod steps;
mod store;
pub mod webhook;
pub mod workers;

pub use engine::{
    ALREADY_ACTIVE, ASK_AGAIN, AdminKeyOutcome, AdminWrite, AgentEnd, AgentStart, AgentTask,
    AttemptCallOutcome, AutoTaskCounts, AutoTaskLimits, AutoTaskWaitReason, CancelTimer,
    CardAnswered, CatalogueConsent, ChangeKept, CheckedMission, ClaimedMission, ClockConfirmed,
    DelegatedTask, DelegationEnd, Edit, Engine, EngineError, Finish, HandStart, ImportOutcome,
    InvoiceSubmitted, KeepDisplay, MAX_ACTIVE_MISSIONS, MAX_ACTIVE_TIMERS, MAX_DEFINITION_BYTES,
    MAX_KEPT, MAX_TIMER_MINUTES, NOT_FOUND, NamedUse, NewMission, NewTask, NewTimer, NoteRun,
    NoteSubmitted, PersonaAutoTaskCounts, PersonaAutoTaskLimits, PersonaResumed, PersonaRetired,
    PersonaUse, Proposal, ReplacementWrite, ReplayEventOutcome, ReplayEventReport,
    ReplayInputUnavailable, ReplayOutcome, ReplayOutputEffect, ReplayPartialReason, ReplayReport,
    ReplaySeenEffect, ReplayTaskEffect, ReplayTaskEffectKind, ResolvedAutoTaskLimits,
    RestoreSettled, RestoredHome, RetentionSaved, Rhythm, RunCancelOutcome, StopMission, TaskEdit,
    TestCasesOutcome, TimerCreator, UNKNOWN_VERSION, WebhookEvent, WebhookProvisioned, WebhookStop,
    WorkflowCall, WorkflowCallState, WorkflowPauseAction, WorkflowPauseOutcome,
    WorkflowRetirementAction, WorkflowRetirementOutcome, local_today, restored_position,
};
pub use guard::Permit;
pub use refusal::{NoteReason, Refusal};
pub use source::{ActiveSource, SourceAdmission, SourceClaim, SourceStop};
pub use store::{Outgoing, Posted, Sending};
pub use store::{
    latest_schema_version, migration_marker, pre_migration_copies, unfinished_run_states,
};

// Cargo's dev-derived profiles are not necessarily tests or non-production.
// Production builds must not enable test-support, regardless of profile.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
#[doc(hidden)]
pub mod test_support;

/// The bytes the current user may still write on the filesystem holding `path`. An error rather
/// than a guess when it cannot be measured; quotas are not counted.
#[cfg(unix)]
pub fn available_bytes(path: &std::path::Path) -> std::io::Result<u64> {
    let stat = nix::sys::statvfs::statvfs(path).map_err(std::io::Error::from)?;
    #[allow(clippy::useless_conversion)] // statvfs integer widths vary across Unix targets.
    u64::from(stat.blocks_available())
        .checked_mul(u64::from(stat.fragment_size()))
        .ok_or_else(|| std::io::Error::other("filesystem free-space overflow"))
}

/// The bytes the current user may still write: not measured on this platform.
#[cfg(not(unix))]
pub fn available_bytes(_: &std::path::Path) -> std::io::Result<u64> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "filesystem space probing is unavailable on this platform",
    ))
}
