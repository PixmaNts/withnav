//! Card persistence. Every decision is taken inside one writer transaction, so a card's answer and
//! its application are compare-and-swaps on committed state, across surfaces and restarts.
#![allow(clippy::disallowed_macros)]

use super::views::{CardRecord, card_record};
use super::{Store, StoreError, claim::map_store_error};
use crate::cards::{
    self, Answer, AnswerOutcome, Answering, CardState, CreateOutcome, NewCard, Subject,
};
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunError, clock_ms};
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Arc;

/// What answering a card did, with the card as the answer's transaction left it (none for a
/// missing card).
#[derive(Debug)]
pub(crate) struct AnswerResult {
    pub(crate) answered: Answered,
    pub(crate) card: Option<CardRecord>,
}

/// What answering a card did.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Answered {
    /// The card's own outcome. An accepted approval of a change card has activated its version.
    Card(AnswerOutcome),
    /// The extension gained an active version after the proposal: the card is now withdrawn and
    /// nothing was applied.
    StaleBase,
    /// The stored version no longer matches the card: the card is now withdrawn and nothing was
    /// applied.
    Invalidated,
}

fn answer(tx: &Transaction<'_>, answering: &Answering, now_ms: i64) -> rusqlite::Result<Answered> {
    // A step card holds the run of the `ask` step it came from: recording its answer, or finding
    // it expired, resumes that run in the same transaction, so the run takes `on_answer` or
    // `on_refused` on its next claim and never waits for a card nobody can answer.
    let step: bool = tx
        .query_row(
            "SELECT run_id IS NOT NULL FROM card WHERE id=?1",
            [&answering.card_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let answered = match check(tx, answering, now_ms)? {
        Some(outcome) => Answered::Card(outcome),
        // `check` already refused an option that is not one of the card's. A change card is an
        // extension's.
        None if !step && matches!(answering.answer, Answer::Option(_)) => {
            let approved =
                super::extensions::approve(tx, answering, now_ms)?.unwrap_or(Answered::Invalidated);
            let reason = match approved {
                Answered::Card(_) => return Ok(approved),
                Answered::StaleBase => "stale_base",
                Answered::Invalidated => "invalidated",
            };
            tx.execute(
                "UPDATE card SET state='withdrawn' WHERE id=?1 AND state='pending'",
                [&answering.card_id],
            )?;
            record_withdrawal(tx, &answering.card_id, reason)?;
            return Ok(approved);
        }
        None => Answered::Card(record(tx, answering, now_ms)?),
    };
    if step {
        // Only a run still waiting moves: one already resumed or cancelled is left as it is.
        tx.execute(
            "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL, wait_reason=NULL
             WHERE id=(SELECT run_id FROM card WHERE id=?1) AND state='waiting'",
            [&answering.card_id],
        )?;
    }
    Ok(answered)
}

impl Store {
    /// Record a card, bound to what it shows and expiring at `expires_ms`. With `replacing`, the
    /// pending card it names is withdrawn and points to the new one in the same transaction.
    #[cfg(test)]
    pub(crate) async fn create_card(
        &self,
        card: NewCard,
        replacing: Option<String>,
        created_ms: i64,
        expires_ms: i64,
    ) -> Result<CreateOutcome, StoreError> {
        self.write(move |tx| create(tx, &card, replacing.as_deref(), created_ms, expires_ms))
            .await
    }

    /// Claim an application alone, committed by itself. Only for tests and fixtures: production
    /// code claims inside the transaction that applies the change or effect (see
    /// `claim_application`), or a crash between the two would lose the approval.
    #[cfg(test)]
    pub(crate) async fn claim_card_application(
        &self,
        card_id: String,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| claim_application(tx, &card_id, now_ms))
            .await
    }

    /// Withdraw a pending card whose run was cancelled.
    #[cfg(test)]
    pub(crate) async fn withdraw_card(&self, card_id: String) -> Result<bool, StoreError> {
        self.write(move |tx| {
            Ok(tx.execute(
                "UPDATE card SET state='withdrawn' WHERE id=?1 AND state='pending'",
                [&card_id],
            )? == 1
                && record_withdrawal(tx, &card_id, "run_cancelled")?)
        })
        .await
    }

    /// Answer a card at the clock's time when the writer processes it; an approval of an
    /// extension's card puts its version in service in the same transaction.
    pub(crate) async fn answer_card(
        &self,
        answering: Answering,
        clock: Arc<dyn Clock>,
    ) -> Result<AnswerResult, StoreError> {
        self.write(move |tx| {
            let answered = match cards::now_ms(clock.as_ref()) {
                Some(now_ms) => answer(tx, &answering, now_ms)?,
                None => Answered::Card(AnswerOutcome::InvalidClock),
            };
            let card = card_record(tx, &answering.card_id)?;
            Ok(AnswerResult { answered, card })
        })
        .await
    }

    /// Expire every pending card whose deadline is at or before `now_ms`; returns their ids.
    ///
    /// Unused today: the sweep that runs every minute takes only step cards
    /// (`expire_step_cards`, which filters on `run_id`), so a card with no run whose deadline
    /// passed stays `pending` until something else settles it. This method is the whole sweep
    /// that would fix that; it keeps its tests and stays the single implementation of the rule.
    #[allow(dead_code)]
    pub(crate) async fn expire_cards(&self, now_ms: i64) -> Result<Vec<String>, StoreError> {
        self.write(move |tx| {
            let mut ids = tx
                .prepare(
                    "UPDATE card SET state='expired' WHERE state='pending' AND expires_at<=?1
                     RETURNING id",
                )?
                .query_map([now_ms], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            ids.sort();
            Ok(ids)
        })
        .await
    }

    /// Expire every pending step card past its deadline, requeueing the run it waited for in the
    /// same transaction; returns the expired card ids. A change card holds no run, so it is left to
    /// the proposal path. The run resumes on its next claim and takes `on_refused`.
    pub(crate) async fn expire_step_cards(&self, now_ms: i64) -> Result<Vec<String>, StoreError> {
        self.write(move |tx| {
            let pending: Vec<(String, String)> = tx
                .prepare(
                    "SELECT id, run_id FROM card
                     WHERE state='pending' AND expires_at<=?1 AND run_id IS NOT NULL",
                )?
                .query_map([now_ms], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut ids = Vec::with_capacity(pending.len());
            for (id, run_id) in pending {
                tx.execute(
                    "UPDATE card SET state='expired' WHERE id=?1 AND state='pending'",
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

/// What the driver does with an `ask` step once it has looked up or created the step's card.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AskResolved {
    /// The card is fresh or still pending: the run is now `waiting`, its claim released.
    Wait,
    /// The card was answered: the owner chose this option, on this request.
    Answered(String, serde_json::Value),
    /// The card was refused: the run takes `on_refused`.
    Refused,
    /// Nobody answered it, ignored or expired: the run takes `on_refused` and says so.
    Unanswered,
    /// The run is asked to stop, or its card was withdrawn with it: it ends cancelled.
    Withdrawn,
}

fn invalid(reason: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(reason.into())
}

/// What a waiting run waits for, as `run.wait_reason` stores it. The queries that wake runs match
/// these words.
#[derive(Clone, Copy, Debug)]
pub(in crate::store) enum WaitReason {
    /// The owner's answer to a card, or its expiry.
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
    /// Create or resolve the card of one `ask` step. When no card exists for `card.request_id`, the
    /// card is created and the run's claim is released into `waiting` in the same transaction; when
    /// one exists, its state alone decides the branch: the card is the single source of the
    /// outcome, so of two answers only one survives the compare-and-swap. The deadline is timed
    /// from the clock read inside the writer transaction, so a card is never overdue the moment it
    /// is created.
    pub(crate) async fn run_ask(
        &self,
        clock: Arc<dyn crate::ports::clock::Clock>,
        token: &ClaimToken,
        card: NewCard,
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
            let (created_ms, expires_ms) = match cards::deadline_ms(clock.as_ref().now()) {
                Ok(deadline) => deadline,
                Err(_) => return Ok(Err(RunError::InvalidClock)),
            };
            let existing: Option<(String, Option<String>, String)> = tx
                .query_row(
                    "SELECT state, answer, request FROM card WHERE request_id=?1",
                    [&card.request_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            match existing {
                None => {
                    match create(tx, &card, None, created_ms, expires_ms)? {
                        CreateOutcome::Created { .. } | CreateOutcome::DuplicateRequest { .. } => {}
                        outcome => {
                            return Err(invalid(format!(
                                "the ask card could not be created: {outcome:?}"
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
                            Err(_) => Err(invalid("an ask card's request is not JSON".into())),
                        },
                        None => Err(invalid("an approved ask card holds no answer".into())),
                    },
                    "refused" => Ok(Ok(AskResolved::Refused)),
                    "ignored" | "expired" => Ok(Ok(AskResolved::Unanswered)),
                    "withdrawn" => Ok(Ok(AskResolved::Withdrawn)),
                    _ => Err(invalid("an ask card has an unknown state".into())),
                },
            }
        })
        .await
        .map_err(map_store_error)?
    }
}

/// Take the right to apply an approved card: true exactly once per card. Must run in the
/// transaction that applies the change or effect, so the application and its record commit
/// together.
pub(in crate::store) fn claim_application(
    tx: &Transaction<'_>,
    card_id: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    Ok(tx.execute(
        "UPDATE card SET applied_at=?2 WHERE id=?1 AND state='approved' AND applied_at IS NULL",
        params![card_id, now_ms],
    )? == 1)
}

/// Say why `card_id`, withdrawn in this transaction, was withdrawn. Returns true.
pub(in crate::store) fn record_withdrawal(
    tx: &Transaction<'_>,
    card_id: &str,
    reason: &str,
) -> rusqlite::Result<bool> {
    tx.execute(
        "INSERT INTO card_withdrawal (card_id, reason) VALUES (?1, ?2)",
        params![card_id, reason],
    )?;
    Ok(true)
}

pub(in crate::store) fn create(
    tx: &Transaction<'_>,
    card: &NewCard,
    replacing: Option<&str>,
    created_ms: i64,
    expires_ms: i64,
) -> rusqlite::Result<CreateOutcome> {
    if let Err(reason) = cards::validate(card) {
        return Ok(CreateOutcome::Invalid(reason));
    }
    if expires_ms <= created_ms {
        return Ok(CreateOutcome::Invalid("a deadline must follow creation"));
    }
    let binding = match cards::binding(card) {
        Ok(binding) => binding,
        Err(reason) => return Ok(CreateOutcome::Invalid(reason)),
    };
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM card WHERE request_id=?1",
            [&card.request_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(card_id) = existing {
        return Ok(CreateOutcome::DuplicateRequest { card_id });
    }
    if let Some(old) = replacing {
        let pending: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM card WHERE id=?1 AND state='pending'",
                [old],
                |row| row.get(0),
            )
            .optional()?;
        if pending.is_none() {
            return Ok(CreateOutcome::NotReplaceable);
        }
    }
    let (change, run, node, iteration) = match &card.subject {
        Subject::Change { change_id } => (Some(change_id.as_str()), None, None, None),
        Subject::Step {
            run_id,
            node_id,
            iteration,
        } => {
            let Ok(iteration) = i64::try_from(*iteration) else {
                return Ok(CreateOutcome::Invalid("iteration out of range"));
            };
            (
                None,
                Some(run_id.as_str()),
                Some(node_id.as_str()),
                Some(iteration),
            )
        }
    };
    if let (Some(run), Some(node), Some(iteration)) = (run, node, iteration) {
        let pending: Option<String> = tx
            .query_row(
                "SELECT id FROM card WHERE run_id=?1 AND node_id=?2 AND iteration=?3
                    AND state='pending' AND id IS NOT ?4",
                params![run, node, iteration, replacing],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(card_id) = pending {
            return Ok(CreateOutcome::PendingExists { card_id });
        }
    }
    // Every check passed; from here the transaction writes. Withdraw before inserting: a step
    // iteration holds at most one pending card.
    if let Some(old) = replacing {
        tx.execute(
            "UPDATE card SET state='withdrawn' WHERE id=?1 AND state='pending'",
            [old],
        )?;
        record_withdrawal(tx, old, "replaced")?;
    }
    let options = serde_json::to_string(&card.options).expect("strings serialize");
    tx.execute(
        "INSERT INTO card (id, request_id, change_id, run_id, node_id, iteration, binding, request,
            options, state, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', ?10, ?11)",
        params![
            card.id,
            card.request_id,
            change,
            run,
            node,
            iteration,
            binding,
            card.request.to_string(),
            options,
            created_ms,
            expires_ms
        ],
    )?;
    if let Some(old) = replacing {
        tx.execute(
            "UPDATE card SET replaced_by=?2 WHERE id=?1",
            params![old, card.id],
        )?;
    }
    Ok(CreateOutcome::Created {
        binding,
        expires_at_ms: expires_ms,
    })
}

/// state, binding, options, expires_at, answer, surface, replaced_by
type CardRow = (
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Whether `answering` can be recorded at `now_ms`: `None` when it can, else the outcome to
/// return. A pending card past its deadline is marked expired here, in the caller's transaction,
/// which must commit so the expiry is kept.
pub(in crate::store) fn check(
    tx: &Transaction<'_>,
    answering: &Answering,
    now_ms: i64,
) -> rusqlite::Result<Option<AnswerOutcome>> {
    let row: Option<CardRow> = tx
        .query_row(
            "SELECT state, binding, options, expires_at, answer, surface, replaced_by
             FROM card WHERE id=?1",
            [&answering.card_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((state, binding, options, expires_at, chosen, surface, replaced_by)) = row else {
        return Ok(Some(AnswerOutcome::Missing));
    };
    let state = cards::parse_state(&state).ok_or(rusqlite::Error::InvalidQuery)?;
    let surface = surface.as_deref().and_then(cards::parse_surface);
    match state {
        CardState::Pending => {}
        CardState::Withdrawn => return Ok(Some(AnswerOutcome::Withdrawn { replaced_by })),
        CardState::Expired => return Ok(Some(AnswerOutcome::Expired)),
        state => {
            return Ok(Some(AnswerOutcome::AlreadyAnswered {
                state,
                answer: chosen,
                surface,
            }));
        }
    }
    // The deadline comes before the binding: a late answer is late whatever version it saw.
    if now_ms >= expires_at {
        tx.execute(
            "UPDATE card SET state='expired' WHERE id=?1 AND state='pending'",
            [&answering.card_id],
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
        Answer::Refuse => (CardState::Refused, None),
        Answer::Ignore => (CardState::Ignored, None),
        Answer::Option(option) => (CardState::Approved, Some(option.as_str())),
    };
    // The compare-and-swap: only a pending card takes an answer.
    let changed = tx.execute(
        "UPDATE card SET state=?2, answer=?3, surface=?4, answered_at=?5
         WHERE id=?1 AND state='pending' AND binding=?6",
        params![
            answering.card_id,
            cards::state_name(&state),
            chosen,
            cards::surface_name(answering.surface),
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
