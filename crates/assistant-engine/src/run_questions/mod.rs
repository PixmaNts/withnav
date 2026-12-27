//! Authorization requests ("questions"): what the owner is asked, until when, and the single answer.
//!
//! A question is bound to exactly what it shows. A step question's binding is the SHA-256 of the RFC 8785
//! canonical JSON of the subject, the request shown and the options. A change question is an
//! extension's: its binding is the SHA-256 of its request alone, which holds the digests of the
//! proposed version, so the binding names the exact version an approval puts in service. An answer names the binding it saw, so an answer to a version the owner
//! did not see is refused. The deadline is fixed at creation,
//! a day later; no answer by then counts as a refusal. Answering is one compare-and-swap from
//! `pending`, so of two answers, from Telegram and the web or before and after a restart, exactly
//! one is recorded; applying an approval is a second compare-and-swap, so it happens once.

use assistant_core::canonical;
use assistant_core::time::instant;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// At most four option buttons fit a question (product specification 6.3).
pub const MAX_OPTIONS: usize = 4;

/// The wire value of a refusal. It is never one of a question's options, so an answer naming it is
/// always the refusal and never an approval with that choice.
pub const REFUSE: &str = "refuse";

/// What a question asks about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Subject {
    /// An `ask` step of a run, at one loop iteration.
    Step {
        run_id: String,
        node_id: String,
        iteration: u64,
    },
}

/// A question to create. `request` is exactly what the question shows and asks to approve.
#[derive(Clone, Debug)]
pub struct NewQuestion {
    pub id: String,
    pub request_id: String,
    pub subject: Subject,
    pub request: Value,
    pub options: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Client {
    Telegram,
    Web,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    /// One of the question's options: the request is approved with that choice.
    Option(String),
    /// The owner refuses.
    Refuse,
    /// « Pas maintenant »: neither yes nor no.
    Ignore,
}

/// An answer as submitted, with the binding the answering client showed.
#[derive(Clone, Debug)]
pub struct Answering {
    pub question_id: String,
    pub binding: String,
    pub answer: Answer,
    pub client: Client,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QuestionState {
    Pending,
    Approved,
    Refused,
    Ignored,
    Expired,
    Withdrawn,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Created {
        binding: String,
        expires_at_ms: i64,
    },
    /// A question with this request id exists: creation is idempotent by request.
    DuplicateRequest {
        question_id: String,
    },
    /// The step iteration already has a pending question.
    PendingExists {
        question_id: String,
    },
    Invalid(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AnswerOutcome {
    /// This answer is the question's answer.
    Accepted(QuestionState),
    /// Another answer came first (or this one, retried): its state, chosen option and client.
    AlreadyAnswered {
        state: QuestionState,
        answer: Option<String>,
        client: Option<Client>,
    },
    /// The submitted binding is not the question's: the owner saw another version.
    Changed,
    Withdrawn,
    /// Past the deadline when processed; the question is now expired, which counts as a refusal.
    Expired,
    UnknownOption,
    Missing,
    /// The clock reads before 1970, so whether the deadline passed is unknown; nothing recorded.
    InvalidClock,
}

/// Why a question cannot be created.
pub(crate) fn validate(question: &NewQuestion) -> Result<(), &'static str> {
    let options = &question.options;
    if question.id.is_empty() || question.request_id.is_empty() {
        return Err("question and request ids must not be empty");
    }
    // A list to choose from offers one option per item.
    let most = if question.request.get("choose").is_some() {
        crate::workers::choose::MAX_ITEMS
    } else {
        MAX_OPTIONS
    };
    if options.is_empty() || options.len() > most {
        return Err("a question has one to four options");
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

/// The binding digest, as 64 lowercase hex digits, of the subject, the request and the options.
pub(crate) fn binding(question: &NewQuestion) -> Result<String, &'static str> {
    let Subject::Step {
        run_id,
        node_id,
        iteration,
    } = &question.subject;
    let subject = json!({"run": run_id, "step": node_id, "iteration": iteration});
    digest(&json!({"subject": subject, "request": question.request, "options": question.options}))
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
    Ok(hex::encode(canonical.sha256))
}

/// How long a question waits for its answer: a day, so that one asked in the night is still there in
/// the morning.
pub const QUESTION_LIFETIME: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// The question's creation and deadline in Unix milliseconds.
pub(crate) fn deadline_ms(created: SystemTime) -> Result<(i64, i64), &'static str> {
    if created < UNIX_EPOCH {
        return Err("clock before 1970");
    }
    let created = instant::since_epoch_ms(created).ok_or("clock out of range")?;
    let expires = i64::try_from(QUESTION_LIFETIME.as_millis())
        .ok()
        .and_then(|lifetime| created.checked_add(lifetime))
        .filter(|ms| instant::from_ms(*ms).is_some())
        .ok_or("clock out of range")?;
    Ok((created, expires))
}

pub(crate) fn state_name(state: &QuestionState) -> &'static str {
    match state {
        QuestionState::Pending => "pending",
        QuestionState::Approved => "approved",
        QuestionState::Refused => "refused",
        QuestionState::Ignored => "ignored",
        QuestionState::Expired => "expired",
        QuestionState::Withdrawn => "withdrawn",
    }
}

pub(crate) fn parse_state(text: &str) -> Option<QuestionState> {
    Some(match text {
        "pending" => QuestionState::Pending,
        "approved" => QuestionState::Approved,
        "refused" => QuestionState::Refused,
        "ignored" => QuestionState::Ignored,
        "expired" => QuestionState::Expired,
        "withdrawn" => QuestionState::Withdrawn,
        _ => return None,
    })
}

pub(crate) fn client_name(client: Client) -> &'static str {
    match client {
        Client::Telegram => "telegram",
        Client::Web => "web",
    }
}

pub(crate) fn parse_client(text: &str) -> Option<Client> {
    match text {
        "telegram" => Some(Client::Telegram),
        "web" => Some(Client::Web),
        _ => None,
    }
}

/// Time a new question from the clock and record it; the store validates and binds it. Tests and
/// fixtures only: production questions are created inside the transaction that records what they ask.
#[cfg(test)]
pub(crate) async fn create(
    store: &crate::store::Store,
    clock: &dyn crate::ports::clock::Clock,
    question: NewQuestion,
) -> Result<CreateOutcome, crate::store::StoreError> {
    match deadline_ms(clock.now()) {
        Ok((created, expires)) => store.create_question(question, created, expires).await,
        Err(reason) => Ok(CreateOutcome::Invalid(reason)),
    }
}

/// The clock's time in Unix milliseconds, or `None` before 1970 or past the range.
pub(crate) fn now_ms(clock: &dyn crate::ports::clock::Clock) -> Option<i64> {
    instant::since_epoch_ms(clock.now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_question() -> NewQuestion {
        NewQuestion {
            id: "c".into(),
            request_id: "r".into(),
            subject: Subject::Step {
                run_id: "run".into(),
                node_id: "confirm".into(),
                iteration: 0,
            },
            request: json!({"shown": "Pay EDF 82.00 EUR?"}),
            options: vec!["pay".into(), "later".into()],
        }
    }

    #[test]
    fn the_refusal_is_never_an_option() {
        let mut question = step_question();
        question.options = vec!["pay".into(), REFUSE.into()];
        assert_eq!(validate(&question), Err("the refusal is not an option"));
    }

    #[test]
    fn question_binding_covers_subject_request_and_options() {
        let base = step_question();
        let digest = |question: &NewQuestion| binding(question).unwrap();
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
