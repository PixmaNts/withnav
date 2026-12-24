//! Test cases for a pending workflow proposal: bounded synthetic events run through the private
//! in-memory simulation with canned ports. The proposal is read once, read-only; nothing is
//! activated, expired, dispatched or written to the live store.

use assistant_api::web::{
    CardItem, MAX_TEST_CASE_NAME, MAX_TEST_CASES, TestCase, TestCasesReport, TestVerdict,
};

use super::{Engine, EngineError, RUN_STATES, diagnostic};
use crate::store::simulation::ReplaySnapshotOutcome;

/// The reports kept per engine; the oldest is forgotten first.
const KEPT_REPORTS: usize = 16;

/// The last report of a proposal with the cases that produced it, so the owner can run exactly
/// those again.
pub(super) struct KeptTest {
    pub(super) report: TestCasesReport,
    cases: Vec<TestCase>,
}

/// What asking to run test cases found.
#[derive(Clone, Debug, PartialEq)]
pub enum TestCasesOutcome {
    Ran(Box<TestCasesReport>),
    MissingCard,
    NotChangeCard,
    NotWorkflowChange,
    NotPending {
        state: String,
    },
    Expired,
    StaleBase,
    Invalidated,
    /// Another test run holds the engine's single slot: a run builds a private store per case,
    /// and the owner's page and the Coordinator would otherwise stack them.
    Busy,
    /// A re-run was asked for a proposal no case has run on since the host started.
    NoKeptCases,
}

impl Engine {
    /// Run `cases` against the workflow proposal pending card `card_id` stands for, new or
    /// modified. The report is kept in memory for the card's view while its proposal stands.
    pub async fn test_proposal(
        &self,
        card_id: &str,
        cases: &[TestCase],
    ) -> Result<TestCasesOutcome, EngineError> {
        valid_cases(cases)?;
        self.run_test_cases(card_id, Some(cases)).await
    }

    /// Hold the single test slot as a run in progress does, so the host's tests can meet a busy
    /// engine without racing a real run (its tests do not build the engine's `test-support`).
    #[doc(hidden)]
    pub fn hold_test_slot(&self) -> tokio::sync::OwnedSemaphorePermit {
        std::sync::Arc::clone(&self.test_runs)
            .try_acquire_owned()
            .expect("the test slot is free")
    }

    /// Run again the cases last run on the proposal `card_id` carries now.
    pub async fn rerun_test_cases(&self, card_id: &str) -> Result<TestCasesOutcome, EngineError> {
        self.run_test_cases(card_id, None).await
    }

    async fn run_test_cases(
        &self,
        card_id: &str,
        given: Option<&[TestCase]>,
    ) -> Result<TestCasesOutcome, EngineError> {
        let Ok(_slot) = self.test_runs.try_acquire() else {
            return Ok(TestCasesOutcome::Busy);
        };
        let now_ms = self.now_ms();
        let snapshot =
            match self
                .store
                .proposal_snapshot(card_id.to_owned(), self.host(), now_ms)?
            {
                Ok(snapshot) => snapshot,
                Err(refusal) => {
                    return match refusal {
                        ReplaySnapshotOutcome::MissingCard => Ok(TestCasesOutcome::MissingCard),
                        ReplaySnapshotOutcome::NotChangeCard => Ok(TestCasesOutcome::NotChangeCard),
                        ReplaySnapshotOutcome::NotWorkflowChange => {
                            Ok(TestCasesOutcome::NotWorkflowChange)
                        }
                        ReplaySnapshotOutcome::NotPending { state } => {
                            Ok(TestCasesOutcome::NotPending { state })
                        }
                        ReplaySnapshotOutcome::Expired => Ok(TestCasesOutcome::Expired),
                        ReplaySnapshotOutcome::StaleBase => Ok(TestCasesOutcome::StaleBase),
                        ReplaySnapshotOutcome::Invalidated => Ok(TestCasesOutcome::Invalidated),
                        other => Err(EngineError::Store(format!(
                            "a proposal snapshot refused with {other:?}"
                        ))),
                    };
                }
            };
        let cases = match given {
            Some(cases) => cases.to_vec(),
            None => {
                let kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
                match kept.iter().find(|old| {
                    old.report.card_id == card_id
                        && old.report.proposed_hash == snapshot.candidate.proposed_hash
                }) {
                    Some(old) => old.cases.clone(),
                    None => return Ok(TestCasesOutcome::NoKeptCases),
                }
            }
        };
        let reports =
            crate::workers::test_cases::run_cases(&snapshot, &cases, now_ms, &self.rules()).await?;
        let count = |verdict| {
            u32::try_from(
                reports
                    .iter()
                    .filter(|case| case.verdict == verdict)
                    .count(),
            )
            .unwrap_or(u32::MAX)
        };
        let report = TestCasesReport {
            card_id: card_id.to_owned(),
            workflow: snapshot.candidate.workflow_id.clone(),
            proposed_hash: snapshot.candidate.proposed_hash.clone(),
            ran_at: time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
                .ok()
                .and_then(|at| {
                    at.format(&time::format_description::well_known::Rfc3339)
                        .ok()
                })
                .unwrap_or_default(),
            passed: count(TestVerdict::Pass),
            failed: count(TestVerdict::Fail),
            partial: count(TestVerdict::Partial),
            cases: reports,
        };
        let mut kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|old| old.report.card_id != report.card_id);
        if kept.len() >= KEPT_REPORTS {
            kept.pop_front();
        }
        kept.push_back(KeptTest {
            report: report.clone(),
            cases,
        });
        Ok(TestCasesOutcome::Ran(Box::new(report)))
    }

    /// `item` with the last test-case report of its proposal, when one ran on this exact
    /// definition.
    pub(super) fn with_test_report(&self, mut item: CardItem) -> CardItem {
        if let Some(change) = item.change.as_mut() {
            let kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
            change.test_report = kept
                .iter()
                .find(|old| {
                    old.report.card_id == item.id
                        && old.report.proposed_hash == change.proposed_hash
                })
                .map(|old| old.report.clone());
        }
        item
    }
}

/// The request as a whole: how many cases, how long a label, which end state a run can have.
fn valid_cases(cases: &[TestCase]) -> Result<(), EngineError> {
    if cases.is_empty() || cases.len() > MAX_TEST_CASES {
        return Err(EngineError::Invalid(vec![diagnostic(
            "cases",
            "between 1 and 20",
        )]));
    }
    let mut errors = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        if case
            .name
            .as_ref()
            .is_some_and(|name| name.chars().count() > MAX_TEST_CASE_NAME)
        {
            errors.push(diagnostic(
                &format!("cases/{index}/name"),
                "at most 120 characters",
            ));
        }
        if case
            .expect
            .state
            .as_ref()
            .is_some_and(|state| !RUN_STATES.iter().any(|(name, _)| name == state))
        {
            errors.push(diagnostic(
                &format!("cases/{index}/expect/state"),
                "a run state: held, queued, running, waiting, succeeded, failed, timed_out, stopped or cancelled",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(EngineError::Invalid(errors))
    }
}
