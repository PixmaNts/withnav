//! Test cases for a pending workflow proposal: bounded synthetic events run through the private
//! in-memory simulation with canned ports. The proposal is read once, read-only; nothing is
//! activated, expired, dispatched or written to the live store.

use bosco_core::api::web::{
    MAX_TEST_CASE_NAME, MAX_TEST_CASES, TestCase, TestCasesReport, TestVerdict,
};
use bosco_core::time::instant;

use super::query::diagnostic;
use super::{Engine, EngineError};
use crate::store::RUN_STATES;
use crate::store::simulation::ReplaySnapshotOutcome;
use bosco_core::api::web::Diagnostic;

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
    /// No open proposal of a version has this id.
    Missing,
    /// It offers a source, which takes no case.
    NotWorkflow,
    /// The proposal can no longer be accepted as it is.
    Blocked(Vec<Diagnostic>),
    /// Another test run holds the engine's single slot: a run builds a private store per case,
    /// and the owner's page and Bosco would otherwise stack them.
    Busy,
    /// A re-run was asked for a proposal no case has run on since the host started.
    NoKeptCases,
}

impl Engine {
    /// Run `cases` against the open workflow proposal `id`, new or modified. The report is kept
    /// in memory for the proposal's sheet.
    pub async fn test_proposal(
        &self,
        id: &str,
        cases: &[TestCase],
    ) -> Result<TestCasesOutcome, EngineError> {
        valid_cases(cases)?;
        self.run_test_cases(id, Some(cases)).await
    }

    /// Hold the single test slot as a run in progress does, so the host's tests can meet a busy
    /// engine without racing a real run.
    #[cfg(any(test, all(feature = "test-support", bosco_test_support)))]
    pub fn hold_test_slot(&self) -> tokio::sync::OwnedSemaphorePermit {
        std::sync::Arc::clone(&self.test_runs)
            .try_acquire_owned()
            .expect("the test slot is free")
    }

    /// Run again the cases last run on proposal `id`.
    pub async fn rerun_test_cases(&self, id: &str) -> Result<TestCasesOutcome, EngineError> {
        self.run_test_cases(id, None).await
    }

    async fn run_test_cases(
        &self,
        id: &str,
        given: Option<&[TestCase]>,
    ) -> Result<TestCasesOutcome, EngineError> {
        let Ok(_slot) = self.test_runs.try_acquire() else {
            return Ok(TestCasesOutcome::Busy);
        };
        let now_ms = self.now_ms();
        let snapshot = match self
            .store
            .proposal_snapshot(id.to_owned(), self.host(), now_ms)?
        {
            Ok(snapshot) => snapshot,
            Err(refusal) => {
                return match refusal {
                    ReplaySnapshotOutcome::Missing => Ok(TestCasesOutcome::Missing),
                    ReplaySnapshotOutcome::NotWorkflow => Ok(TestCasesOutcome::NotWorkflow),
                    ReplaySnapshotOutcome::Blocked(why) => Ok(TestCasesOutcome::Blocked(why)),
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
                match kept.iter().find(|old| old.report.proposal == id) {
                    Some(old) => old.cases.clone(),
                    None => return Ok(TestCasesOutcome::NoKeptCases),
                }
            }
        };
        let reports = crate::workers::test_cases::run_cases(
            &snapshot,
            &cases,
            now_ms,
            self.owner_zone.clone(),
        )
        .await?;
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
            proposal: id.to_owned(),
            workflow: snapshot.candidate.workflow_id.clone(),
            ran_at: instant::text(now_ms).unwrap_or_default(),
            passed: count(TestVerdict::Pass),
            failed: count(TestVerdict::Fail),
            partial: count(TestVerdict::Partial),
            cases: reports,
        };
        let mut kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|old| old.report.proposal != report.proposal);
        if kept.len() >= KEPT_REPORTS {
            kept.pop_front();
        }
        kept.push_back(KeptTest {
            report: report.clone(),
            cases,
        });
        Ok(TestCasesOutcome::Ran(Box::new(report)))
    }

    /// The last test-case report run on proposal `id`.
    pub(super) fn test_report(&self, id: &str) -> Option<TestCasesReport> {
        let kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter()
            .find(|old| old.report.proposal == id)
            .map(|old| old.report.clone())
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
