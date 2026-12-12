//! Read-only mail ingress. Polling has no durable side effects; the engine's intake ledger
//! (`crate::mail_intake`) owns the cursor, the dedup and the health.

mod thunderbird;

use std::path::PathBuf;

use futures_util::future::BoxFuture;
use time::OffsetDateTime;

pub use crate::mailbox::Mail;
pub use thunderbird::{LocatedMail, ThunderbirdConfig, ThunderbirdProbe, ThunderbirdSource};

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error(transparent)]
    Fixture(#[from] crate::mailbox::ReadError),
    #[error("fixture reader stopped")]
    FixtureWorker,
    #[error("invalid Thunderbird configuration")]
    Configuration,
    #[error("Thunderbird MCP is unavailable")]
    Unavailable,
    #[error("Thunderbird folder refresh was not confirmed")]
    Refresh,
    #[error(
        "Thunderbird folder count could not be reconciled with admitted mail and the current window"
    )]
    Count,
    #[error(
        "Thunderbird older-region count grew beyond the committed baseline; possible backdated arrival"
    )]
    Backdated,
    #[error("Thunderbird polling window exceeds 1000 messages")]
    WindowLimit,
    #[error("configured Thunderbird account or folder not found")]
    Scope,
    #[error("Thunderbird does not advertise compatible {0} capability")]
    Capability(&'static str),
    #[error("Thunderbird {0} request failed")]
    Request(&'static str),
    #[error("invalid Thunderbird {0} response")]
    Response(&'static str),
    #[error("Thunderbird enumeration incomplete or unstable")]
    Incomplete,
}

/// A batch can include already recorded messages: the intake deduplicates durably by source and
/// message id, and records a read error as the source's health instead of a batch
/// (`crate::mail_intake::MailIntake::poll_once`).
pub trait MailSource: Send + Sync {
    fn reconciliation_scope(&self) -> Option<String> {
        None
    }
    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn read<'a>(
        &'a self,
        committed_cursor: Option<&'a str>,
        now: OffsetDateTime,
        history: &'a History,
    ) -> BoxFuture<'a, Result<Batch, MailError>>;
}

#[derive(Debug)]
pub struct Batch {
    pub mails: Vec<Mail>,
    pub baseline: Option<Baseline>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Baseline {
    pub start: OffsetDateTime,
    pub checked_at: OffsetDateTime,
    pub older_count: usize,
}

/// What a reader knows of the folder from earlier polls.
#[derive(Default)]
pub struct History {
    pub baseline: Option<Baseline>,
    /// When each recorded message was received.
    pub admitted_dates: Vec<OffsetDateTime>,
    /// Mail received before this instant is never taken in: a window never starts earlier, so
    /// a message it skips is counted among the older ones, never as an unexplained arrival.
    pub floor: Option<OffsetDateTime>,
    /// When the oldest recorded message still awaiting screening was received: a window never
    /// starts later, so that message is read again until it is screened (no body is kept).
    pub pending_since: Option<OffsetDateTime>,
}

pub struct FixtureSource {
    dir: PathBuf,
}

impl FixtureSource {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
}

impl MailSource for FixtureSource {
    fn read<'a>(
        &'a self,
        committed_cursor: Option<&'a str>,
        _now: OffsetDateTime,
        _history: &'a History,
    ) -> BoxFuture<'a, Result<Batch, MailError>> {
        let dir = self.dir.clone();
        let cursor = committed_cursor.map(str::to_owned);
        Box::pin(async move {
            let mails = tokio::task::spawn_blocking(move || {
                crate::mailbox::read_after(&dir, cursor.as_deref())
            })
            .await
            .map_err(|_| MailError::FixtureWorker)??;
            Ok(Batch {
                mails,
                baseline: None,
            })
        })
    }
}
