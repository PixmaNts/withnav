//! Action proposals and the existing permit-gated actuator boundary.
//!
//! Proposals do not execute or yield a node result. N1 limit failures have
//! distinct retry and branch semantics and must not be mapped to tool failures.

use crate::Permit;
use crate::ports::actuator::{Actuator, EffectOutcome};
use serde_json::Value;

/// Local proposals need authorization and a store-owned transaction that
/// applies the action and checkpoints its actual outcome together.
#[derive(Debug, PartialEq)]
pub enum LocalAction {
    Output {
        name: String,
        value: Value,
    },
    TaskCreate {
        data: Value,
    },
    TaskUpdate {
        task_id: String,
        expected_revision: u64,
        data: Value,
    },
}

/// The caller must bind the request to the permit and persist its effect class
/// at commit 1. The caller must supervise the call in its own task: a timeout
/// must not drop an in-flight effect. Every outcome needs a store-owned commit 2
/// together with the node result and checkpoint, including failed or doubtful
/// outcomes and successful effects whose result fails schema validation.
/// A guard refusal happens before this function and is a separate outcome.
pub async fn execute_tool<A: Actuator>(
    actuator: &A,
    permit: Permit,
    request: A::Request,
) -> EffectOutcome<A::Response, A::Error> {
    actuator.perform(permit, request).await
}
