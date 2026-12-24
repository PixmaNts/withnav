//! Passive timers: a reminder the owner or a persona sets, once ("in 4 hours") or every few
//! minutes, that leaves a notice when it is due. Nothing runs and no model is called at the
//! deadline. The host runs [`Engine::run_timers`] for as long as it serves, whether or not a
//! browser is open; the notices wait in `engine.db` until the owner acknowledges them.
//!
//! Missed time is caught up once (docs/architecture/assistant-engine.md, section 3.5): a timer
//! due while the host was off fires once when it comes back, its notice counting every missed
//! occurrence, and a recurring one moves on to its next occurrence after now.

use std::time::{Duration, SystemTime};

use assistant_api::web::{Diagnostic, NoticeItem, TimerItem};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{Engine, EngineError};
use crate::store::timers::{Cancelled, NewTimerRow};

/// The most active timers at once, whoever set them.
pub const MAX_ACTIVE: i64 = 100;
/// The longest delay or interval, in minutes: a year.
pub const MAX_MINUTES: u64 = 366 * 24 * 60;
/// The longest label, in characters.
pub const MAX_LABEL: usize = 200;
/// The longest the worker sleeps between two checks, so a changed wall clock is noticed.
const MAX_SLEEP: Duration = Duration::from_secs(60);

/// Who sets a timer. The caller authenticated it; nothing in the request names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimerCreator {
    Owner,
    /// A persona, from the conversation it was set in when there is one.
    Persona {
        id: String,
        conversation: Option<String>,
    },
}

/// What a timer says and when it fires: in `in_minutes` or `at`, then every `every_minutes`
/// when given; `every_minutes` alone fires first one interval from now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewTimer {
    pub label: String,
    pub in_minutes: Option<u64>,
    /// An RFC 3339 instant.
    pub at: Option<String>,
    pub every_minutes: Option<u64>,
}

/// What a cancellation did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelTimer {
    Cancelled(TimerItem),
    /// No such timer, or another persona's.
    Missing,
    /// It already fired (a one-shot) or was cancelled.
    NotActive(TimerItem),
}

fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_timer".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

pub(super) fn millis(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn minutes(path: &str, value: u64, errors: &mut Vec<Diagnostic>) -> i64 {
    if !(1..=MAX_MINUTES).contains(&value) {
        errors.push(invalid(
            path,
            &format!("between 1 and {MAX_MINUTES} minutes"),
        ));
        return 0;
    }
    i64::try_from(value * 60_000).unwrap_or(i64::MAX)
}

/// When something set `in_minutes` from `now` or `at`, then every `every_minutes`, first
/// comes due, and its interval in milliseconds: the timing rules timers and scheduled missions
/// share. `every_minutes` alone first comes due one interval from now. A refused field adds its
/// diagnostic to `errors`.
pub(super) fn schedule(
    in_minutes: Option<u64>,
    at: Option<&str>,
    every_minutes: Option<u64>,
    now: i64,
    errors: &mut Vec<Diagnostic>,
) -> (i64, Option<i64>) {
    let interval = every_minutes.map(|every| minutes("every_minutes", every, errors));
    let first = match (in_minutes, at, interval) {
        (Some(delay), None, _) => now.saturating_add(minutes("in_minutes", delay, errors)),
        (None, Some(at), _) => match OffsetDateTime::parse(at, &Rfc3339) {
            Ok(at) => {
                let at = i64::try_from(at.unix_timestamp_nanos() / 1_000_000).unwrap_or(0);
                if at <= now {
                    errors.push(invalid("at", "in the past: give a later instant"));
                } else if at - now > i64::try_from(MAX_MINUTES * 60_000).unwrap_or(i64::MAX) {
                    errors.push(invalid("at", "more than a year from now"));
                }
                at
            }
            Err(_) => {
                errors.push(invalid("at", "expected an RFC 3339 instant"));
                0
            }
        },
        (None, None, Some(interval)) => now.saturating_add(interval),
        (None, None, None) => {
            errors.push(invalid(
                "in_minutes",
                "give in_minutes, at, or every_minutes alone",
            ));
            0
        }
        (Some(_), Some(_), _) => {
            errors.push(invalid("at", "give in_minutes or at, not both"));
            0
        }
    };
    (first, interval)
}

impl Engine {
    /// Sets `timer` for `creator`.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, or when
    /// [`MAX_ACTIVE`] timers are already active; nothing written.
    pub async fn create_timer(
        &self,
        creator: TimerCreator,
        timer: NewTimer,
    ) -> Result<TimerItem, EngineError> {
        let now = millis(self.clock.now());
        let mut errors = Vec::new();
        let label = timer.label.trim();
        if !assistant_core::kanban::fits(label, MAX_LABEL) {
            errors.push(invalid(
                "label",
                &format!("between 1 and {MAX_LABEL} characters"),
            ));
        }
        let (first, interval) = schedule(
            timer.in_minutes,
            timer.at.as_deref(),
            timer.every_minutes,
            now,
            &mut errors,
        );
        let (persona, conversation) = match creator {
            TimerCreator::Owner => (None, None),
            TimerCreator::Persona { id, conversation } => {
                if id.is_empty() {
                    errors.push(invalid("creator", "the persona is unknown"));
                }
                (Some(id), conversation)
            }
        };
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let created = self
            .store
            .create_timer(
                NewTimerRow {
                    id: super::fresh_id("timer", self.clock.now()),
                    label: label.to_owned(),
                    persona,
                    conversation,
                    interval_ms: interval,
                    first_due: first,
                    created_at: now,
                },
                MAX_ACTIVE,
            )
            .await?;
        let Some(created) = created else {
            return Err(EngineError::Invalid(vec![invalid(
                "",
                &format!("{MAX_ACTIVE} timers are already active: cancel one first"),
            )]));
        };
        self.timers.notify_one();
        Ok(created)
    }

    /// Cancels timer `id`; with `persona`, only a timer that persona set. Its unread notice
    /// stays until the owner acknowledges it.
    pub async fn cancel_timer(
        &self,
        id: &str,
        persona: Option<&str>,
    ) -> Result<CancelTimer, EngineError> {
        let (outcome, timer) = self
            .store
            .cancel_timer(id.to_owned(), persona.map(str::to_owned))
            .await?;
        self.timers.notify_one();
        Ok(match (outcome, timer) {
            (Cancelled::Done, Some(timer)) => CancelTimer::Cancelled(timer),
            (Cancelled::Refused, Some(timer)) => CancelTimer::NotActive(timer),
            _ => CancelTimer::Missing,
        })
    }

    /// Timers, newest first (at most 200): the active ones, or all; a persona's own when given.
    pub fn timers(
        &self,
        active_only: bool,
        persona: Option<&str>,
    ) -> Result<Vec<TimerItem>, EngineError> {
        Ok(self.store.timers(active_only, persona.map(str::to_owned))?)
    }

    /// Notices, newest first (at most 200): the unread ones, or all; a persona's own when given.
    pub fn notices(
        &self,
        unread_only: bool,
        persona: Option<&str>,
    ) -> Result<Vec<NoticeItem>, EngineError> {
        let mut notices = self
            .store
            .notices(unread_only, persona.map(str::to_owned))?;
        // What extensions tell him is his alone: no persona reads it.
        if persona.is_none() {
            notices.extend(self.message_notices(unread_only)?);
            notices.sort_by(|a, b| b.fired_at.cmp(&a.fired_at));
            notices.truncate(200);
        }
        Ok(notices)
    }

    /// Marks notice `id` read for the owner; reading it again changes nothing. `None` when
    /// there is no such notice.
    pub async fn acknowledge_notice(&self, id: i64) -> Result<Option<NoticeItem>, EngineError> {
        let now = millis(self.clock.now());
        Ok(self.store.acknowledge_notice(id, now).await?)
    }

    /// Fires every timer due now; returns how many fired.
    pub async fn fire_due_timers(&self) -> Result<usize, EngineError> {
        Ok(self.store.fire_due_timers(millis(self.clock.now())).await?)
    }

    /// Fires timers as they come due, until the task running it is dropped. A failed firing is
    /// logged and tried again at the next wake-up.
    pub async fn run_timers(self) {
        loop {
            if let Err(error) = self.fire_due_timers().await {
                tracing::error!(%error, "firing due timers failed");
            }
            let now = self.clock.now();
            let next = match self.store.next_timer_due() {
                Ok(Some(ms)) => {
                    SystemTime::UNIX_EPOCH + Duration::from_millis(ms.max(0).unsigned_abs())
                }
                Ok(None) => now + MAX_SLEEP,
                Err(error) => {
                    tracing::error!(%error, "reading the next timer failed");
                    now + MAX_SLEEP
                }
            };
            let wake = next.min(now + MAX_SLEEP);
            let changed = self.timers.notified();
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = changed => {}
            }
        }
    }
}

#[cfg(test)]
mod tests;
