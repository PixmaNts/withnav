//! Test cases for a pending workflow proposal: bounded synthetic events run through the private
//! in-memory simulation with canned ports. The proposal is read once, read-only; nothing is
//! activated, expired, dispatched or written to the live store.

use assistant_api::web::{CardItem, MAX_TEST_CASES, TestCase, TestCasesReport, TestVerdict};

use super::{Engine, EngineError, diagnostic};
use crate::store::simulation::ReplaySnapshotOutcome;

/// The reports kept per engine; the oldest is forgotten first.
const KEPT_REPORTS: usize = 16;

/// What asking to run test cases found.
#[derive(Clone, Debug, PartialEq)]
pub enum TestCasesOutcome {
    Ran(Box<TestCasesReport>),
    MissingCard,
    NotChangeCard,
    NotWorkflowChange,
    NotPending { state: String },
    Expired,
    StaleBase,
    Invalidated,
}

impl Engine {
    /// Run `cases` against the workflow proposal pending card `card_id` stands for, new or
    /// modified. The report is kept in memory for the card's view while its proposal stands.
    pub async fn test_proposal(
        &self,
        card_id: &str,
        cases: &[TestCase],
    ) -> Result<TestCasesOutcome, EngineError> {
        if cases.is_empty() || cases.len() > MAX_TEST_CASES {
            return Err(EngineError::Invalid(vec![diagnostic(
                "cases",
                "between 1 and 20",
            )]));
        }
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
        let reports =
            crate::workers::test_cases::run_cases(&snapshot, cases, now_ms, &self.rules).await?;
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
        kept.retain(|old| old.card_id != report.card_id);
        if kept.len() >= KEPT_REPORTS {
            kept.pop_front();
        }
        kept.push_back(report.clone());
        Ok(TestCasesOutcome::Ran(Box::new(report)))
    }

    /// `item` with the last test-case report of its proposal, when one ran on this exact
    /// definition.
    pub(super) fn with_test_report(&self, mut item: CardItem) -> CardItem {
        if let Some(change) = item.change.as_mut() {
            let kept = self.test_reports.lock().unwrap_or_else(|e| e.into_inner());
            change.test_report = kept
                .iter()
                .find(|report| {
                    report.card_id == item.id && report.proposed_hash == change.proposed_hash
                })
                .cloned();
        }
        item
    }
}
