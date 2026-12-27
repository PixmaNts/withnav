//! Passive reminders: a reminder the owner or a persona sets, once ("in 4 hours") or every few
//! minutes, that leaves a firing when it is due. Nothing runs and no model is called at the
//! deadline. The host runs [`Engine::run_reminders`] for as long as it serves, whether or not a
//! browser is open; the firings wait in `engine.db` until the owner acknowledges them.
//!
//! Missed time is caught up once (docs/architecture/assistant-engine.md, section 3.5): a reminder
//! due while the host was off fires once when it comes back, its firing counting every missed
//! occurrence, and a recurring one moves on to its next occurrence after now.

use crate::ids::fresh_id;
use assistant_core::time::instant;
use std::time::SystemTime;

use assistant_api::web::{Diagnostic, ReminderFiring, ReminderItem};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{Engine, EngineError};
use crate::store::reminders::{Cancelled, NewReminderRow};

/// The most active reminders at once, whoever set them.
pub const MAX_ACTIVE: i64 = 100;
/// The longest delay or interval, in minutes: a year.
pub const MAX_MINUTES: u64 = 366 * 24 * 60;
/// The longest label, in characters.
pub const MAX_LABEL: usize = 200;
/// Who sets a reminder. The caller authenticated it; nothing in the request names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReminderCreator {
    Owner,
    /// A persona, from the conversation it was set in when there is one.
    Persona {
        id: String,
        conversation: Option<String>,
    },
}

/// What a reminder says and when it fires: in `in_minutes` or `at`, then every `every_minutes`
/// when given; `every_minutes` alone fires first one interval from now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewReminder {
    pub label: String,
    pub in_minutes: Option<u64>,
    /// An RFC 3339 instant.
    pub at: Option<String>,
    pub every_minutes: Option<u64>,
}

/// What a cancellation did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelReminder {
    Cancelled(ReminderItem),
    /// No such reminder, or another persona's.
    Missing,
    /// It already fired (a one-shot) or was cancelled.
    NotActive(ReminderItem),
}

fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_reminder".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

/// A clock reading in milliseconds, 0 before 1970: what reminders and scheduled tasks compare.
pub(super) fn millis(at: SystemTime) -> i64 {
    instant::since_epoch_ms(at).unwrap_or(0)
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
/// comes due, and its interval in milliseconds: the timing rules reminders and scheduled scheduled tasks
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
                let at = instant::to_ms(at).unwrap_or(0);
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
    /// Sets `reminder` for `creator`.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, or when
    /// [`MAX_ACTIVE`] reminders are already active; nothing written.
    pub async fn create_reminder(
        &self,
        creator: ReminderCreator,
        reminder: NewReminder,
    ) -> Result<ReminderItem, EngineError> {
        let now = millis(self.clock.now());
        let mut errors = Vec::new();
        let label = reminder.label.trim();
        if !assistant_core::kanban::fits(label, MAX_LABEL) {
            errors.push(invalid(
                "label",
                &format!("between 1 and {MAX_LABEL} characters"),
            ));
        }
        let (first, interval) = schedule(
            reminder.in_minutes,
            reminder.at.as_deref(),
            reminder.every_minutes,
            now,
            &mut errors,
        );
        let (persona, conversation) = match creator {
            ReminderCreator::Owner => (None, None),
            ReminderCreator::Persona { id, conversation } => {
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
            .create_reminder(
                NewReminderRow {
                    id: fresh_id("reminder", self.clock.now()),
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
                &format!("{MAX_ACTIVE} reminders are already active: cancel one first"),
            )]));
        };
        self.reminders.notify_one();
        Ok(created)
    }

    /// Cancels reminder `id`; with `persona`, only a reminder that persona set. Its unread firing
    /// stays until the owner acknowledges it.
    pub async fn cancel_reminder(
        &self,
        id: &str,
        persona: Option<&str>,
    ) -> Result<CancelReminder, EngineError> {
        let (outcome, reminder) = self
            .store
            .cancel_reminder(id.to_owned(), persona.map(str::to_owned))
            .await?;
        self.reminders.notify_one();
        Ok(match (outcome, reminder) {
            (Cancelled::Done, Some(reminder)) => CancelReminder::Cancelled(reminder),
            (Cancelled::Refused, Some(reminder)) => CancelReminder::NotActive(reminder),
            _ => CancelReminder::Missing,
        })
    }

    /// Reminders, newest first (at most 200): the active ones, or all; a persona's own when given.
    pub fn reminders(
        &self,
        active_only: bool,
        persona: Option<&str>,
    ) -> Result<Vec<ReminderItem>, EngineError> {
        Ok(self
            .store
            .reminders(active_only, persona.map(str::to_owned))?)
    }

    /// Firings, newest first (at most 200): the unread ones, or all; a persona's own when given.
    pub fn firings(
        &self,
        unread_only: bool,
        persona: Option<&str>,
    ) -> Result<Vec<ReminderFiring>, EngineError> {
        let mut firings = self
            .store
            .firings(unread_only, persona.map(str::to_owned))?;
        // What extensions tell him is his alone: no persona reads it.
        if persona.is_none() {
            firings.extend(self.message_firings(unread_only)?);
            firings.sort_by(|a, b| b.fired_at.cmp(&a.fired_at));
            firings.truncate(200);
        }
        Ok(firings)
    }

    /// Marks firing `id` read for the owner; reading it again changes nothing. `None` when
    /// there is no such firing.
    pub async fn acknowledge_firing(&self, id: i64) -> Result<Option<ReminderFiring>, EngineError> {
        let now = millis(self.clock.now());
        Ok(self.store.acknowledge_firing(id, now).await?)
    }

    /// Fires every reminder due now; returns how many fired.
    pub async fn fire_due_reminders(&self) -> Result<usize, EngineError> {
        Ok(self
            .store
            .fire_due_reminders(millis(self.clock.now()))
            .await?)
    }

    /// Fires reminders as they come due, until the task running it is dropped. A failed firing is
    /// logged and tried again at the next wake-up.
    pub async fn run_reminders(self) {
        loop {
            if let Err(error) = self.fire_due_reminders().await {
                tracing::error!(%error, "firing due reminders failed");
            }
            let next = self.store.next_reminder_due().unwrap_or_else(|error| {
                tracing::error!(%error, "reading the next reminder failed");
                None
            });
            self.sleep_until_due(next, self.reminders.notified()).await;
        }
    }
}

#[cfg(test)]
mod tests;
