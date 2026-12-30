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
use crate::store::test_cases::Untestable;
use bosco_core::api::web::Diagnostic;

/// The reports kept per engine; the oldest is forgotten first.
const KEPT_REPORTS: usize = 16;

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
        let now_ms = self.now_ms();
        let snapshot = match self
            .store
            .proposal_snapshot(id.to_owned(), self.host(), now_ms)?
        {
            Ok(snapshot) => snapshot,
            Err(Untestable::Missing) => return Ok(TestCasesOutcome::Missing),
            Err(Untestable::NotWorkflow) => return Ok(TestCasesOutcome::NotWorkflow),
            Err(Untestable::Blocked(why)) => return Ok(TestCasesOutcome::Blocked(why)),
        };
        let reports = crate::workers::test_cases::run_cases(
            &snapshot,
            cases,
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
            workflow: snapshot.workflow_id.clone(),
            ran_at: instant::text(now_ms).unwrap_or_default(),
            passed: count(TestVerdict::Pass),
            failed: count(TestVerdict::Fail),
            partial: count(TestVerdict::Partial),
            cases: reports,
        };
        let mut kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|old| old.proposal != report.proposal);
        if kept.len() >= KEPT_REPORTS {
            kept.pop_front();
        }
        kept.push_back(report.clone());
        Ok(TestCasesOutcome::Ran(Box::new(report)))
    }

    /// The last test-case report run on proposal `id`.
    pub(super) fn test_report(&self, id: &str) -> Option<TestCasesReport> {
        let kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().find(|old| old.proposal == id).cloned()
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

#[cfg(test)]
mod tests;
