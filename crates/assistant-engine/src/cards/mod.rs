//! Authorization requests ("cards"): what the owner is asked, until when, and the single answer.
//!
//! A card is bound to exactly what it shows: its binding is the SHA-256 of the RFC 8785 canonical
//! JSON of the subject, the request shown and the options. An answer names the binding it saw, so
//! an answer to a version the owner did not see is refused. The deadline is fixed at creation by
//! the time rules (one hour, or one hour after quiet hours end for a non-urgent card created
//! during them); no answer by then counts as a refusal. Answering is one compare-and-swap from
//! `pending`, so of two answers, from Telegram and the web or before and after a restart, exactly
//! one is recorded; applying an approval is a second compare-and-swap, so it happens once.

#![allow(dead_code)] // Card creation and answering are wired by run waits and the surfaces.

use assistant_core::canonical;
use assistant_core::time::quiet::{QuietHours, card_deadline};
use assistant_core::time::zone::Zone;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use time::OffsetDateTime;

/// At most four option buttons fit a card (product specification 6.3).
pub const MAX_OPTIONS: usize = 4;

/// What a card asks about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Subject {
    /// A proposed structural change awaiting approval.
    Change { change_id: String },
    /// An `ask` step of a run, at one loop iteration.
    Step {
        run_id: String,
        node_id: String,
        iteration: u64,
    },
}

/// A card to create. `request` is exactly what the card shows and asks to approve.
#[derive(Clone, Debug)]
pub struct NewCard {
    pub id: String,
    pub request_id: String,
    pub subject: Subject,
    pub request: Value,
    pub options: Vec<String>,
    pub urgent: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Telegram,
    Web,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    /// One of the card's options: the request is approved with that choice.
    Option(String),
    /// The owner refuses.
    Refuse,
}

/// An answer as submitted, with the binding the answering surface showed.
#[derive(Clone, Debug)]
pub struct Answering {
    pub card_id: String,
    pub binding: String,
    pub answer: Answer,
    pub surface: Surface,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CardState {
    Pending,
    Approved,
    Refused,
    Expired,
    Withdrawn,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Created {
        binding: String,
        expires_at_ms: i64,
    },
    /// A card with this request id exists: creation is idempotent by request.
    DuplicateRequest {
        card_id: String,
    },
    /// The step iteration already has a pending card.
    PendingExists {
        card_id: String,
    },
    /// The card to replace is no longer pending (answered, expired or withdrawn).
    NotReplaceable,
    Invalid(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AnswerOutcome {
    /// This answer is the card's answer.
    Accepted(CardState),
    /// Another answer came first (or this one, retried): its state, chosen option and surface.
    AlreadyAnswered {
        state: CardState,
        answer: Option<String>,
        surface: Option<Surface>,
    },
    /// The submitted binding is not the card's: the owner saw another version.
    Changed,
    Withdrawn {
        replaced_by: Option<String>,
    },
    /// Past the deadline when processed; the card is now expired, which counts as a refusal.
    Expired,
    UnknownOption,
    Missing,
    /// The clock reads before 1970, so whether the deadline passed is unknown; nothing recorded.
    InvalidClock,
}

/// Why a card cannot be created.
pub(crate) fn validate(card: &NewCard) -> Result<(), &'static str> {
    let options = &card.options;
    if card.id.is_empty() || card.request_id.is_empty() {
        return Err("card and request ids must not be empty");
    }
    if options.is_empty() || options.len() > MAX_OPTIONS {
        return Err("a card has one to four options");
    }
    if options.iter().any(String::is_empty)
        || (1..options.len()).any(|i| options[..i].contains(&options[i]))
    {
        return Err("options must be distinct and not empty");
    }
    Ok(())
}

/// The binding digest: SHA-256 of the canonical JSON of the subject, the request and the
/// options, as 64 lowercase hex digits.
pub(crate) fn binding(card: &NewCard) -> Result<String, &'static str> {
    let subject = match &card.subject {
        Subject::Change { change_id } => json!({"change": change_id}),
        Subject::Step {
            run_id,
            node_id,
            iteration,
        } => json!({"run": run_id, "step": node_id, "iteration": iteration}),
    };
    let bound = json!({"subject": subject, "request": card.request, "options": card.options});
    // RFC 8785 writes numbers as binary64, so integers beyond 2^53 would collide
    // (9007199254740993 and 9007199254740992 give one binding). The strict parser refuses them.
    let bytes = serde_json::to_vec(&bound).map_err(|_| "the request is not JSON")?;
    let bound = canonical::parse(&bytes)
        .map_err(|_| "the request holds a number that cannot be bound exactly")?;
    let canonical =
        canonical::encode(&bound).map_err(|_| "the request cannot be written as canonical JSON")?;
    Ok(canonical
        .sha256
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// The card's absolute deadline in Unix milliseconds, from the time rules.
pub(crate) fn deadline_ms(
    created: SystemTime,
    urgent: bool,
    quiet: &QuietHours,
    zone: &dyn Zone,
) -> Result<(i64, i64), &'static str> {
    let millis = |t: SystemTime| -> Result<i64, &'static str> {
        let elapsed = t
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock before 1970")?;
        i64::try_from(elapsed.as_millis()).map_err(|_| "clock out of range")
    };
    let created_ms = millis(created)?;
    // `OffsetDateTime::from(SystemTime)` panics past year 9999; this conversion reports it.
    let created = OffsetDateTime::from_unix_timestamp_nanos(i128::from(created_ms) * 1_000_000)
        .map_err(|_| "clock out of range")?;
    let deadline = card_deadline(created, urgent, quiet, zone)
        .map_err(|_| "the configured time zone gives no deadline for this instant")?;
    Ok((created_ms, millis(SystemTime::from(deadline))?))
}

pub(crate) fn state_name(state: &CardState) -> &'static str {
    match state {
        CardState::Pending => "pending",
        CardState::Approved => "approved",
        CardState::Refused => "refused",
        CardState::Expired => "expired",
        CardState::Withdrawn => "withdrawn",
    }
}

pub(crate) fn parse_state(text: &str) -> Option<CardState> {
    Some(match text {
        "pending" => CardState::Pending,
        "approved" => CardState::Approved,
        "refused" => CardState::Refused,
        "expired" => CardState::Expired,
        "withdrawn" => CardState::Withdrawn,
        _ => return None,
    })
}

pub(crate) fn surface_name(surface: Surface) -> &'static str {
    match surface {
        Surface::Telegram => "telegram",
        Surface::Web => "web",
    }
}

pub(crate) fn parse_surface(text: &str) -> Option<Surface> {
    match text {
        "telegram" => Some(Surface::Telegram),
        "web" => Some(Surface::Web),
        _ => None,
    }
}

/// The settings card deadlines depend on.
#[derive(Clone, Debug)]
pub struct CardRules {
    pub quiet: QuietHours,
    pub zone: std::sync::Arc<dyn Zone>,
}

/// Time a new card from the clock and record it; the store validates and binds it.
pub(crate) async fn create(
    store: &crate::store::Store,
    clock: &dyn crate::ports::clock::Clock,
    rules: &CardRules,
    card: NewCard,
) -> Result<CreateOutcome, crate::store::StoreError> {
    match deadline_ms(clock.now(), card.urgent, &rules.quiet, rules.zone.as_ref()) {
        Ok((created, expires)) => store.create_card(card, None, created, expires).await,
        Err(reason) => Ok(CreateOutcome::Invalid(reason)),
    }
}

/// Replace a pending card by a new one, for a change edited before its answer: the old card is
/// withdrawn and points to the new one in the same transaction, so no moment exists where the
/// old one still takes an answer after the new one was recorded.
pub(crate) async fn replace(
    store: &crate::store::Store,
    clock: &dyn crate::ports::clock::Clock,
    rules: &CardRules,
    old: String,
    card: NewCard,
) -> Result<CreateOutcome, crate::store::StoreError> {
    match deadline_ms(clock.now(), card.urgent, &rules.quiet, rules.zone.as_ref()) {
        Ok((created, expires)) => store.create_card(card, Some(old), created, expires).await,
        Err(reason) => Ok(CreateOutcome::Invalid(reason)),
    }
}

/// Record an answer at the clock's current time. The time is read when the answer is submitted;
/// it reaches the writer after at most the queue delay, so a card can take an answer submitted
/// just before its deadline and written just after it.
pub(crate) async fn answer(
    store: &crate::store::Store,
    clock: &dyn crate::ports::clock::Clock,
    answering: Answering,
) -> Result<AnswerOutcome, crate::store::StoreError> {
    let now = clock
        .now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok());
    match now {
        Some(now) => store.answer_card(answering, now).await,
        None => Ok(AnswerOutcome::InvalidClock),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_card() -> NewCard {
        NewCard {
            id: "c".into(),
            request_id: "r".into(),
            subject: Subject::Step {
                run_id: "run".into(),
                node_id: "confirm".into(),
                iteration: 0,
            },
            request: json!({"shown": "Pay EDF 82.00 EUR?"}),
            options: vec!["pay".into(), "later".into()],
            urgent: false,
        }
    }

    #[test]
    fn card_binding_covers_subject_request_and_options() {
        let base = step_card();
        let digest = |card: &NewCard| binding(card).unwrap();
        let reference = digest(&base);
        assert_eq!(reference.len(), 64);
        // Ids are not part of what the owner approves; everything shown is.
        let mut renamed = base.clone();
        renamed.id = "other".into();
        renamed.request_id = "other".into();
        assert_eq!(digest(&renamed), reference);
        let mut shown = base.clone();
        shown.request = json!({"shown": "Pay EDF 82.01 EUR?"});
        let mut options = base.clone();
        options.options.reverse();
        let mut iteration = base.clone();
        iteration.subject = Subject::Step {
            run_id: "run".into(),
            node_id: "confirm".into(),
            iteration: 1,
        };
        for changed in [shown, options, iteration] {
            assert_ne!(digest(&changed), reference);
        }
    }
}
