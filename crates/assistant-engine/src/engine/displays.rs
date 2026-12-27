//! The displays the owner keeps from a conversation. The engine stores them, dates them and wakes
//! the ones he wants asked again, through a scheduled task of its own ([`super::scheduled tasks`]); reading
//! again and asking the model are the host's.

use crate::ids::fresh_id;
use assistant_api::display::Answer;
use assistant_api::web::{AnswerRef, Diagnostic, KeptDisplay};
use assistant_core::time::instant;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::scheduled_tasks::{MAX_ACTIVE_SCHEDULED_TASKS, millis};
use super::{Engine, EngineError};
use crate::store::displays::{Full, NewKeptRow};
use crate::store::scheduled_tasks::{DisplayClock, NewScheduledTaskRow, next_occurrence};

/// The most displays kept at once.
pub const MAX_KEPT: i64 = 60;
const MAX_NAME: usize = 120;
const HOUR_MS: i64 = 3_600_000;

/// When a display is asked again, on the owner's clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rhythm {
    Hourly,
    /// Every day at `hour:minute`.
    Daily {
        hour: u8,
        minute: u8,
    },
    /// Every week, `day` counted from Sunday (0).
    Weekly {
        day: u8,
        hour: u8,
        minute: u8,
    },
}

/// A display to keep, checked by the host: `answer` is what is shown first, `recipe` what makes a
/// new one of it, `rhythm` when the persona is asked again.
#[derive(Clone, Debug)]
pub struct KeepDisplay {
    pub name: String,
    pub place: String,
    pub mode: String,
    pub answer: Answer,
    pub recipe: Option<Value>,
    pub source: AnswerRef,
    /// The question asked again; the scheduled task's goal.
    pub question: String,
    pub rhythm: Option<Rhythm>,
}

/// What the owner changes of a kept display; `None` leaves it.
#[derive(Clone, Debug, Default)]
pub struct ChangeKept {
    pub name: Option<String>,
    pub place: Option<String>,
}

fn invalid(path: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: "invalid_display".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

fn check_name(name: &str, errors: &mut Vec<Diagnostic>) -> String {
    let name = name.trim();
    if !assistant_core::kanban::fits(name, MAX_NAME) {
        errors.push(invalid(
            "name",
            format!("between 1 and {MAX_NAME} characters"),
        ));
    }
    name.to_owned()
}

fn check_place(place: &str, errors: &mut Vec<Diagnostic>) {
    if !["today", "page"].contains(&place) {
        errors.push(invalid("place", "today or page"));
    }
}

impl Rhythm {
    /// Its cron expression and usual length; `None` for an hour or a day that does not exist.
    fn clock(&self) -> Option<(String, i64)> {
        let time = |hour: u8, minute: u8| hour < 24 && minute < 60;
        match *self {
            Self::Hourly => Some(("0 * * * *".into(), HOUR_MS)),
            Self::Daily { hour, minute } => {
                time(hour, minute).then(|| (format!("{minute} {hour} * * *"), 24 * HOUR_MS))
            }
            Self::Weekly { day, hour, minute } => (time(hour, minute) && day < 7)
                .then(|| (format!("{minute} {hour} * * {day}"), 7 * 24 * HOUR_MS)),
        }
    }
}

impl Engine {
    /// Keeps a display for the owner, the only one who keeps one.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, or when too many displays
    /// or scheduled tasks exist already; nothing written.
    pub async fn keep_display(&self, keep: KeepDisplay) -> Result<KeptDisplay, EngineError> {
        let now = millis(self.clock.now());
        let mut errors = Vec::new();
        let name = check_name(&keep.name, &mut errors);
        check_place(&keep.place, &mut errors);
        if !["as_is", "recomputed", "asked"].contains(&keep.mode.as_str()) {
            errors.push(invalid("mode", "as_is, recomputed or asked"));
        } else if (keep.mode == "as_is") != keep.recipe.is_none() {
            errors.push(invalid("mode", "only a copy has nothing to read again"));
        }
        // An answer of the 1st kept on the 23rd still tells the figures of the 1st.
        let read_at = OffsetDateTime::parse(&keep.answer.at, &Rfc3339)
            .ok()
            .and_then(instant::to_ms);
        if read_at.is_none() {
            errors.push(invalid("answer.at", "an instant, as RFC 3339 writes it"));
        }
        let id = fresh_id("display", self.clock.now());
        let question = keep.question.trim().to_owned();
        if keep.mode == "asked"
            && !assistant_core::kanban::fits(&question, assistant_core::kanban::MAX_DESCRIPTION)
        {
            errors.push(invalid(
                "question",
                format!(
                    "between 1 and {} characters",
                    assistant_core::kanban::MAX_DESCRIPTION
                ),
            ));
        }
        let scheduled_task = match &keep.rhythm {
            Some(_) if keep.mode != "asked" => {
                errors.push(invalid("rhythm", "only a question asked again has one"));
                None
            }
            Some(rhythm) => {
                let zone = self.owner_zone().0;
                let clock = rhythm.clock().and_then(|(cron, every)| {
                    Some((next_occurrence(&cron, zone, now)?, cron, every))
                });
                if clock.is_none() {
                    errors.push(invalid("rhythm", "no such hour or day"));
                }
                clock.map(|(first_due, cron, every)| NewScheduledTaskRow {
                    id: fresh_id("scheduled_task", self.clock.now()),
                    persona: keep.source.persona.clone(),
                    title: name.clone(),
                    goal: question,
                    interval_ms: Some(every),
                    first_due,
                    created_at: now,
                    display: Some(DisplayClock {
                        display_id: id.clone(),
                        cron,
                        zone: zone.to_owned(),
                    }),
                })
            }
            None => None,
        };
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let row = NewKeptRow {
            id,
            name,
            place: keep.place,
            mode: keep.mode,
            answer: keep.answer,
            recipe: keep.recipe,
            source: keep.source,
            at: now,
            read_at: read_at.unwrap_or(now),
        };
        let kept = self
            .store
            .keep_display(row, scheduled_task, MAX_KEPT, MAX_ACTIVE_SCHEDULED_TASKS)
            .await?;
        self.scheduled_tasks.notify_one();
        kept.map_err(|full| {
            EngineError::Invalid(vec![match full {
                Full::Displays => invalid(
                    "",
                    format!("{MAX_KEPT} displays are already kept: remove one first"),
                ),
                Full::ScheduledTasks => invalid(
                    "rhythm",
                    format!("{MAX_ACTIVE_SCHEDULED_TASKS} scheduled tasks are already active: stop one first"),
                ),
            }])
        })
    }

    /// The displays the owner keeps, in the order he kept them.
    pub fn kept_displays(&self) -> Result<Vec<KeptDisplay>, EngineError> {
        Ok(self.store.kept_displays()?)
    }

    /// A kept display and what makes a new one of it.
    pub fn kept_display(
        &self,
        id: &str,
    ) -> Result<Option<(KeptDisplay, Option<Value>)>, EngineError> {
        Ok(self.store.kept_display(id)?)
    }

    /// Renames or moves a kept display; `None` when there is none.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] for a refused name or place; nothing written.
    pub async fn change_kept_display(
        &self,
        id: &str,
        change: ChangeKept,
    ) -> Result<Option<KeptDisplay>, EngineError> {
        let mut errors = Vec::new();
        let name = change.name.map(|name| check_name(&name, &mut errors));
        if let Some(place) = &change.place {
            check_place(place, &mut errors);
        }
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(self
            .store
            .change_kept_display(id.to_owned(), name, change.place)
            .await?)
    }

    /// Removes a kept display and stops asking it again. The conversation keeps its answer.
    pub async fn remove_kept_display(&self, id: &str) -> Result<bool, EngineError> {
        let removed = self.store.remove_kept_display(id.to_owned()).await?;
        self.scheduled_tasks.notify_one();
        Ok(removed)
    }

    /// Shows `answer` in place of the last one; `None` when the display was removed meanwhile.
    pub async fn refresh_kept_display(
        &self,
        id: &str,
        answer: Answer,
    ) -> Result<Option<KeptDisplay>, EngineError> {
        let now = millis(self.clock.now());
        Ok(self
            .store
            .refresh_kept_display(id.to_owned(), answer, now)
            .await?)
    }

    /// Records why a kept display could not be read again: what it shows, and its date, stay.
    pub async fn kept_display_failed(&self, id: &str, reason: &str) -> Result<(), EngineError> {
        let now = millis(self.clock.now());
        Ok(self
            .store
            .kept_display_failed(id.to_owned(), reason.to_owned(), now)
            .await?)
    }
}

#[cfg(test)]
mod tests;
