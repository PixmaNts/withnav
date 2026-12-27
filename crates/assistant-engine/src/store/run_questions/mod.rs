//! Question persistence. Every decision is taken inside one writer transaction, so a question's answer and
//! its application are compare-and-swaps on committed state, across clients and restarts.
#![allow(clippy::disallowed_macros)]

use super::views::question_by_id;
use super::{Store, StoreError, claim::map_store_error};
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunError, clock_ms};
use crate::run_questions::{
    self, Answer, AnswerOutcome, Answering, CreateOutcome, NewQuestion, QuestionState, Subject,
};
use assistant_api::web::RunQuestion;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Arc;

/// What answering a question did, with the question as the answer's transaction left it (none for a
/// missing question).
#[derive(Debug)]
pub(crate) struct AnswerResult {
    pub(crate) answered: AnswerOutcome,
    pub(crate) question: Option<RunQuestion>,
}

fn answer(
    tx: &Transaction<'_>,
    answering: &Answering,
    now_ms: i64,
) -> rusqlite::Result<AnswerOutcome> {
    let answered = match check(tx, answering, now_ms)? {
        Some(outcome) => outcome,
        None => record(tx, answering, now_ms)?,
    };
    // Recording an answer, or finding the question expired, resumes the run of the `ask` step it came
    // from in the same transaction, so it takes `on_answer` or `on_refused` on its next claim. Only
    // a run still waiting moves: one already resumed or cancelled is left as it is.
    tx.execute(
        "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL, wait_reason=NULL
         WHERE id=(SELECT run_id FROM run_question WHERE id=?1 AND state<>'pending') AND state='waiting'",
        [&answering.question_id],
    )?;
    Ok(answered)
}

impl Store {
    /// Record a question, bound to what it shows and expiring at `expires_ms`.
    #[cfg(test)]
    pub(crate) async fn create_question(
        &self,
        question: NewQuestion,
        created_ms: i64,
        expires_ms: i64,
    ) -> Result<CreateOutcome, StoreError> {
        self.write(move |tx| create(tx, &question, created_ms, expires_ms))
            .await
    }

    /// Withdraw a pending question whose run was cancelled.
    #[cfg(test)]
    pub(crate) async fn withdraw_question(&self, question_id: String) -> Result<bool, StoreError> {
        self.write(move |tx| {
            Ok(tx.execute(
                "UPDATE run_question SET state='withdrawn' WHERE id=?1 AND state='pending'",
                [&question_id],
            )? == 1
                && record_withdrawal(tx, &question_id, "run_cancelled")?)
        })
        .await
    }

    /// Answer a question at the clock's time when the writer processes it.
    pub(crate) async fn answer_run_question(
        &self,
        answering: Answering,
        clock: Arc<dyn Clock>,
    ) -> Result<AnswerResult, StoreError> {
        self.write(move |tx| {
            let answered = match run_questions::now_ms(clock.as_ref()) {
                Some(now_ms) => answer(tx, &answering, now_ms)?,
                None => AnswerOutcome::InvalidClock,
            };
            let question = question_by_id(tx, &answering.question_id)?;
            Ok(AnswerResult { answered, question })
        })
        .await
    }

    /// Expire every pending step question past its deadline, requeueing the run it waited for in the
    /// same transaction; returns the expired question ids. The run resumes on its next claim and takes `on_refused`.
    pub(crate) async fn expire_step_questions(
        &self,
        now_ms: i64,
    ) -> Result<Vec<String>, StoreError> {
        self.write(move |tx| {
            let pending: Vec<(String, String)> = tx
                .prepare(
                    "SELECT id, run_id FROM run_question
                     WHERE state='pending' AND expires_at<=?1",
                )?
                .query_map([now_ms], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut ids = Vec::with_capacity(pending.len());
            for (id, run_id) in pending {
                tx.execute(
                    "UPDATE run_question SET state='expired' WHERE id=?1 AND state='pending'",
                    [&id],
                )?;
                // A run already resumed (an answer won before the expiry) stays as it is: only a
                // still-waiting run is requeued.
                tx.execute(
                    "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL, wait_reason=NULL
                     WHERE id=?1 AND state='waiting'",
                    [&run_id],
                )?;
                ids.push(id);
            }
            Ok(ids)
        })
        .await
    }
}

/// What the driver does with an `ask` step once it has looked up or created the step's question.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AskResolved {
    /// The question is fresh or still pending: the run is now `waiting`, its claim released.
    Wait,
    /// The question was answered: the owner chose this option, on this request.
    Answered(String, serde_json::Value),
    /// The question was refused: the run takes `on_refused`.
    Refused,
    /// Nobody answered it, ignored or expired: the run takes `on_refused` and says so.
    Unanswered,
    /// The run is asked to stop, or its question was withdrawn with it: it ends cancelled.
    Withdrawn,
}

fn invalid(reason: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(reason.into())
}

/// What a waiting run waits for, as `run.wait_reason` stores it. The queries that wake runs match
/// these words.
#[derive(Clone, Copy, Debug)]
pub(in crate::store) enum WaitReason {
    /// The owner's answer to a question, or its expiry.
    Ask,
    /// The end of the workflow it called.
    Call,
    /// The instant of its `schedule` step.
    Schedule,
}

impl WaitReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Call => "call",
            Self::Schedule => "schedule",
        }
    }
}

/// Release a claimed run into `waiting`, keeping its position and allowance. False when the claim
/// no longer holds (another owner, generation or an expiry): the run is not this driver's anymore.
pub(in crate::store) fn park_run(
    tx: &Transaction<'_>,
    run_id: &str,
    owner: &str,
    generation: i64,
    now: i64,
    reason: WaitReason,
) -> rusqlite::Result<bool> {
    Ok(tx.execute(
        "UPDATE run SET state='waiting', claim_owner=NULL, claim_expiry=NULL, wait_reason=?5
         WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4",
        params![run_id, owner, generation, now, reason.as_str()],
    )? == 1)
}

impl Store {
    /// Create or resolve the question of one `ask` step. When no question exists for `question.request_id`, the
    /// question is created and the run's claim is released into `waiting` in the same transaction; when
    /// one exists, its state alone decides the branch: the question is the single source of the
    /// outcome, so of two answers only one survives the compare-and-swap. The deadline is timed
    /// from the clock read inside the writer transaction, so a question is never overdue the moment it
    /// is created.
    pub(crate) async fn run_ask(
        &self,
        clock: Arc<dyn crate::ports::clock::Clock>,
        token: &ClaimToken,
        question: NewQuestion,
    ) -> Result<AskResolved, RunError> {
        let generation = token.generation();
        let run_id = token.run_id().to_owned();
        let owner = token.owner().to_owned();
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            // Read in the transaction that parks the run: one asked to stop since the driver last
            // looked would otherwise wait for an answer nobody owes it.
            let stopping: Option<bool> = tx
                .query_row(
                    "SELECT cancel_requested<>0 FROM run WHERE id=?1 AND state='running'
                     AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4",
                    params![run_id, owner, generation, now],
                    |row| row.get(0),
                )
                .optional()?;
            match stopping {
                None => return Ok(Err(RunError::StaleClaim)),
                Some(true) => return Ok(Ok(AskResolved::Withdrawn)),
                Some(false) => {}
            }
            let (created_ms, expires_ms) = match run_questions::deadline_ms(clock.as_ref().now()) {
                Ok(deadline) => deadline,
                Err(_) => return Ok(Err(RunError::InvalidClock)),
            };
            let existing: Option<(String, Option<String>, String)> = tx
                .query_row(
                    "SELECT state, answer, request FROM run_question WHERE request_id=?1",
                    [&question.request_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            match existing {
                None => {
                    match create(tx, &question, created_ms, expires_ms)? {
                        CreateOutcome::Created { .. } | CreateOutcome::DuplicateRequest { .. } => {}
                        outcome => {
                            return Err(invalid(format!(
                                "the ask question could not be created: {outcome:?}"
                            )));
                        }
                    }
                    if !park_run(tx, &run_id, &owner, generation, now, WaitReason::Ask)? {
                        return Ok(Err(RunError::StaleClaim));
                    }
                    Ok(Ok(AskResolved::Wait))
                }
                Some((state, answer, request)) => match state.as_str() {
                    "pending" => {
                        if !park_run(tx, &run_id, &owner, generation, now, WaitReason::Ask)? {
                            return Ok(Err(RunError::StaleClaim));
                        }
                        Ok(Ok(AskResolved::Wait))
                    }
                    "approved" => match answer {
                        Some(option) => match serde_json::from_str(&request) {
                            Ok(request) => Ok(Ok(AskResolved::Answered(option, request))),
                            Err(_) => {
                                Err(invalid("a step's question's request is not JSON".into()))
                            }
                        },
                        None => Err(invalid("an approved ask question holds no answer".into())),
                    },
                    "refused" => Ok(Ok(AskResolved::Refused)),
                    "ignored" | "expired" => Ok(Ok(AskResolved::Unanswered)),
                    "withdrawn" => Ok(Ok(AskResolved::Withdrawn)),
                    _ => Err(invalid("a step's question has an unknown state".into())),
                },
            }
        })
        .await
        .map_err(map_store_error)?
    }
}

/// Say why `question_id`, withdrawn in this transaction, was withdrawn. Returns true.
pub(in crate::store) fn record_withdrawal(
    tx: &Transaction<'_>,
    question_id: &str,
    reason: &str,
) -> rusqlite::Result<bool> {
    tx.execute(
        "INSERT INTO run_question_withdrawal (question_id, reason) VALUES (?1, ?2)",
        params![question_id, reason],
    )?;
    Ok(true)
}

pub(in crate::store) fn create(
    tx: &Transaction<'_>,
    question: &NewQuestion,
    created_ms: i64,
    expires_ms: i64,
) -> rusqlite::Result<CreateOutcome> {
    if let Err(reason) = run_questions::validate(question) {
        return Ok(CreateOutcome::Invalid(reason));
    }
    if expires_ms <= created_ms {
        return Ok(CreateOutcome::Invalid("a deadline must follow creation"));
    }
    let binding = match run_questions::binding(question) {
        Ok(binding) => binding,
        Err(reason) => return Ok(CreateOutcome::Invalid(reason)),
    };
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM run_question WHERE request_id=?1",
            [&question.request_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(question_id) = existing {
        return Ok(CreateOutcome::DuplicateRequest { question_id });
    }
    let Subject::Step {
        run_id,
        node_id,
        iteration,
    } = &question.subject;
    let Ok(iteration) = i64::try_from(*iteration) else {
        return Ok(CreateOutcome::Invalid("iteration out of range"));
    };
    let pending: Option<String> = tx
        .query_row(
            "SELECT id FROM run_question WHERE run_id=?1 AND node_id=?2 AND iteration=?3 AND state='pending'",
            params![run_id, node_id, iteration],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(question_id) = pending {
        return Ok(CreateOutcome::PendingExists { question_id });
    }
    let options = serde_json::to_string(&question.options).expect("strings serialize");
    tx.execute(
        "INSERT INTO run_question (id, request_id, run_id, node_id, iteration, binding, request,
            options, state, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?10)",
        params![
            question.id,
            question.request_id,
            run_id,
            node_id,
            iteration,
            binding,
            question.request.to_string(),
            options,
            created_ms,
            expires_ms
        ],
    )?;
    Ok(CreateOutcome::Created {
        binding,
        expires_at_ms: expires_ms,
    })
}

/// state, binding, options, expires_at, answer, client
type QuestionRow = (String, String, String, i64, Option<String>, Option<String>);

/// Whether `answering` can be recorded at `now_ms`: `None` when it can, else the outcome to
/// return. A pending question past its deadline is marked expired here, in the caller's transaction,
/// which must commit so the expiry is kept.
pub(in crate::store) fn check(
    tx: &Transaction<'_>,
    answering: &Answering,
    now_ms: i64,
) -> rusqlite::Result<Option<AnswerOutcome>> {
    let row: Option<QuestionRow> = tx
        .query_row(
            "SELECT state, binding, options, expires_at, answer, client
             FROM run_question WHERE id=?1",
            [&answering.question_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((state, binding, options, expires_at, chosen, client)) = row else {
        return Ok(Some(AnswerOutcome::Missing));
    };
    let state = run_questions::parse_state(&state).ok_or(rusqlite::Error::InvalidQuery)?;
    let client = client.as_deref().and_then(run_questions::parse_client);
    match state {
        QuestionState::Pending => {}
        QuestionState::Withdrawn => return Ok(Some(AnswerOutcome::Withdrawn)),
        QuestionState::Expired => return Ok(Some(AnswerOutcome::Expired)),
        state => {
            return Ok(Some(AnswerOutcome::AlreadyAnswered {
                state,
                answer: chosen,
                client,
            }));
        }
    }
    // The deadline comes before the binding: a late answer is late whatever version it saw.
    if now_ms >= expires_at {
        tx.execute(
            "UPDATE run_question SET state='expired' WHERE id=?1 AND state='pending'",
            [&answering.question_id],
        )?;
        return Ok(Some(AnswerOutcome::Expired));
    }
    if answering.binding != binding {
        return Ok(Some(AnswerOutcome::Changed));
    }
    if let Answer::Option(option) = &answering.answer {
        let options: Vec<String> =
            serde_json::from_str(&options).map_err(|_| rusqlite::Error::InvalidQuery)?;
        if !options.contains(option) {
            return Ok(Some(AnswerOutcome::UnknownOption));
        }
    }
    Ok(None)
}

/// Record `answering`, which [`check`] passed in this same transaction.
pub(in crate::store) fn record(
    tx: &Transaction<'_>,
    answering: &Answering,
    now_ms: i64,
) -> rusqlite::Result<AnswerOutcome> {
    let (state, chosen) = match &answering.answer {
        Answer::Refuse => (QuestionState::Refused, None),
        Answer::Ignore => (QuestionState::Ignored, None),
        Answer::Option(option) => (QuestionState::Approved, Some(option.as_str())),
    };
    // The compare-and-swap: only a pending question takes an answer.
    let changed = tx.execute(
        "UPDATE run_question SET state=?2, answer=?3, client=?4, answered_at=?5
         WHERE id=?1 AND state='pending' AND binding=?6",
        params![
            answering.question_id,
            run_questions::state_name(&state),
            chosen,
            run_questions::client_name(answering.client),
            now_ms,
            answering.binding
        ],
    )?;
    // Unreachable inside one writer transaction; an error rather than a misleading outcome.
    if changed != 1 {
        return Err(rusqlite::Error::StatementChangedRows(changed));
    }
    Ok(AnswerOutcome::Accepted(state))
}

#[cfg(test)]
mod tests;
