//! The owner's tries of a proposed workflow: test cases with canned results, each in a private
//! copy, answering a bounded report. Nothing is activated, persisted or executed outside it.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_core::api::web::{Diagnostic, MAX_TEST_CASES, TestCasesRequest};
use bosco_engine::TestCasesOutcome;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{ByOwner, Object, PathOf};

/// The most bytes a test-case body may take: at most 20 cases with their events and fixtures.
const MAX_TEST_CASES_BYTES: usize = 256 * 1024;

/// Runs 1 to 20 test cases against the open workflow proposal; `{"rerun": true}` runs again the
/// cases last run on it. `404 not_found` for no open proposal, `409 change_invalid` when it can
/// no longer be accepted, `409 no_kept_cases` for a re-run with nothing kept,
/// `422 not_workflow_change` for a source, `422 invalid` for an out-of-bounds case count, a name
/// over 120 characters or an unknown expected state, `409 preview_in_progress` while another test
/// run holds the engine's slot.
pub(super) async fn test_cases(
    _: ByOwner,
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(request): Object<TestCasesRequest, MAX_TEST_CASES_BYTES>,
) -> Result<impl IntoResponse, Refusal> {
    let outcome = match (request.rerun, request.cases) {
        (true, None) => state.engine.rerun_test_cases(&id).await?,
        (false, Some(cases)) if !cases.is_empty() && cases.len() <= MAX_TEST_CASES => {
            state.engine.test_proposal(&id, &cases).await?
        }
        // Exactly one of the two: cases to run, or the kept cases to run again.
        (true, Some(_)) | (false, None) => return Err(problem::malformed().into()),
        _ => return Err(case_count()),
    };
    let refused = match outcome {
        TestCasesOutcome::Ran(report) => return Ok(Json(*report)),
        TestCasesOutcome::Missing => problem::not_found(),
        TestCasesOutcome::NotWorkflow => {
            let status = StatusCode::UNPROCESSABLE_ENTITY;
            problem::problem(status, "not_workflow_change", vec![])
        }
        TestCasesOutcome::Blocked(why) => {
            problem::problem(StatusCode::CONFLICT, "change_invalid", why)
        }
        TestCasesOutcome::Busy => problem::conflict("preview_in_progress"),
        TestCasesOutcome::NoKeptCases => problem::conflict("no_kept_cases"),
    };
    Err(refused.into())
}

fn case_count() -> Refusal {
    let why = Diagnostic::new("cases", "cases", "between 1 and 20");
    problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", vec![why]).into()
}
