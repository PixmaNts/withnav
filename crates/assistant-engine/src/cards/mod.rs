//! Authorization requests ("cards"): what the owner is asked, until when, and the single answer.
//!
//! A card is bound to exactly what it shows. A step card's binding is the SHA-256 of the RFC 8785
//! canonical JSON of the subject, the request shown and the options. A change card's request is
//! the change itself ([`change_request`]: target, base and proposed digests, rights delta), and
//! its binding is the SHA-256 of that object alone, so the binding names the exact version an
//! approval activates. An answer names the binding it saw, so an answer to a version the owner
//! did not see is refused. The deadline is fixed at creation by
//! the time rules (one hour, or one hour after quiet hours end for a non-urgent card created
//! during them); no answer by then counts as a refusal. Answering is one compare-and-swap from
//! `pending`, so of two answers, from Telegram and the web or before and after a restart, exactly
//! one is recorded; applying an approval is a second compare-and-swap, so it happens once.

use assistant_core::canonical;
use assistant_core::time::quiet::{QuietHours, card_deadline};
use assistant_core::time::zone::Zone;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use time::OffsetDateTime;

/// At most four option buttons fit a card (product specification 6.3).
pub const MAX_OPTIONS: usize = 4;

/// The wire value of a refusal. It is never one of a card's options, so an answer naming it is
/// always the refusal and never an approval with that choice.
pub const REFUSE: &str = "refuse";

/// The option a change card offers: activate exactly the version shown.
pub const APPROVE: &str = "approve";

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
    // A list to choose from offers one option per item.
    let most = if card.request.get("choose").is_some() {
        crate::workers::choose::MAX_ITEMS
    } else {
        MAX_OPTIONS
    };
    if options.is_empty() || options.len() > most {
        return Err("a card has one to four options");
    }
    if options.iter().any(String::is_empty)
        || (1..options.len()).any(|i| options[..i].contains(&options[i]))
    {
        return Err("options must be distinct and not empty");
    }
    if options.iter().any(|option| option == REFUSE) {
        return Err("the refusal is not an option");
    }
    Ok(())
}

/// What a change card asks the owner to approve, as hashed into its binding: the target, the
/// digest of the active version it replaces (`null` for a new target), the digest of the proposed
/// version and the rights delta (`{"added":[],"removed":[]}` when nothing changes).
pub(crate) fn change_request(
    target_kind: &str,
    target_id: &str,
    base_hash: Option<&str>,
    proposed_hash: &str,
    rights_delta: &Value,
) -> Value {
    json!({
        "target": {"kind": target_kind, "id": target_id},
        "base_hash": base_hash,
        "proposed_hash": proposed_hash,
        "rights_delta": rights_delta,
    })
}

/// The binding digest, as 64 lowercase hex digits: for a change card, SHA-256 of the canonical
/// JSON of its request (the change, [`change_request`]); for a step card, of the subject, the
/// request and the options.
pub(crate) fn binding(card: &NewCard) -> Result<String, &'static str> {
    let bound = match &card.subject {
        Subject::Change { .. } => card.request.clone(),
        Subject::Step {
            run_id,
            node_id,
            iteration,
        } => {
            let subject = json!({"run": run_id, "step": node_id, "iteration": iteration});
            json!({"subject": subject, "request": card.request, "options": card.options})
        }
    };
    digest(&bound)
}

/// SHA-256 of the RFC 8785 canonical JSON of `bound`, as 64 lowercase hex digits.
pub(crate) fn digest(bound: &Value) -> Result<String, &'static str> {
    // RFC 8785 writes numbers as binary64, so integers beyond 2^53 would collide
    // (9007199254740993 and 9007199254740992 give one binding). The strict parser refuses them.
    let bytes = serde_json::to_vec(bound).map_err(|_| "the request is not JSON")?;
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

/// Time a new card from the clock and record it; the store validates and binds it. Tests and
/// fixtures only: production cards are created inside the transaction that records what they ask.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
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

/// Record an answer at the clock's time when the writer processes it, not when it was submitted:
/// an answer queued before the deadline and processed at or after it is late. Tests and fixtures
/// only: production answers go through `Store::answer_activating`.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) async fn answer(
    store: &crate::store::Store,
    clock: std::sync::Arc<dyn crate::ports::clock::Clock>,
    answering: Answering,
) -> Result<AnswerOutcome, crate::store::StoreError> {
    store.answer_card(answering, clock).await
}

/// The clock's time in Unix milliseconds, or `None` before 1970 or past the range.
pub(crate) fn now_ms(clock: &dyn crate::ports::clock::Clock) -> Option<i64> {
    clock
        .now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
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

    // The exact bytes a change card's binding hashes, pinned: a change here changes every
    // binding an owner was ever shown, so an approval would no longer match its card.
    #[test]
    fn change_binding_golden_vector() {
        let request = change_request(
            "workflow",
            "matin",
            None,
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            &json!({"added": [], "removed": []}),
        );
        let canonical = canonical::encode(&request).unwrap();
        assert_eq!(
            String::from_utf8(canonical.bytes).unwrap(),
            r#"{"base_hash":null,"proposed_hash":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","rights_delta":{"added":[],"removed":[]},"target":{"id":"matin","kind":"workflow"}}"#
        );
        let card = NewCard {
            id: "c".into(),
            request_id: "r".into(),
            subject: Subject::Change {
                change_id: "change".into(),
            },
            request: request.clone(),
            options: vec![APPROVE.into()],
            urgent: false,
        };
        // The change object alone is hashed, not wrapped with the subject and options.
        assert_eq!(binding(&card).unwrap(), digest(&request).unwrap());
        assert_eq!(
            binding(&card).unwrap(),
            "416ded6f4cee0f224bce3ee62694ff7ccf4386fd592811e978298876d51c399a"
        );
    }

    #[test]
    fn the_refusal_is_never_an_option() {
        let mut card = step_card();
        card.options = vec!["pay".into(), REFUSE.into()];
        assert_eq!(validate(&card), Err("the refusal is not an option"));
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
