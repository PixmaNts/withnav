//! Project bounded metadata without copying inputs, outputs or secret values.

use assistant_core::execution::RunState;

/// A node's structural metadata and numeric model usage; no input or output is accepted here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeHistory {
    pub node_id: String,
    pub iteration: u64,
    pub duration_ms: Option<u64>,
    pub usage: Option<assistant_api::web::ModelUsage>,
    pub decision: Option<String>,
    /// The stable code of the failure that ended the run at this node, if it is the failing one.
    pub failure: Option<String>,
    /// This question had an empty list to choose from, so it was never asked.
    pub nothing_found: bool,
    pub unanswered: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RunHistory {
    pub state: RunState,
    pub nodes: Vec<NodeHistory>,
    /// At least one node was omitted by the caller-supplied bound.
    pub truncated: bool,
}

/// Preserve input order; the caller chooses and enforces an appropriate limit.
/// Upstream must provide safe node identifiers. Payloads are omitted for all
/// workflows until a trusted masking and retention path is available.
pub fn project(
    state: RunState,
    nodes: impl IntoIterator<Item = NodeHistory>,
    limit: usize,
) -> RunHistory {
    let mut nodes = nodes.into_iter();
    let selected: Vec<_> = nodes.by_ref().take(limit).collect();
    let truncated = nodes.next().is_some();
    RunHistory {
        state,
        nodes: selected,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_carries_structure_only() {
        let nodes = vec![NodeHistory {
            node_id: "extract".into(),
            iteration: 2,
            duration_ms: Some(12),
            usage: None,
            decision: None,
            failure: None,
            nothing_found: false,
            unanswered: false,
        }];
        let result = project(RunState::Failed, nodes.clone(), 1);
        assert_eq!(
            result,
            RunHistory {
                state: RunState::Failed,
                nodes,
                truncated: false
            }
        );
    }

    #[test]
    fn projection_bounds_the_number_of_nodes_and_marks_omission() {
        let nodes = (0..3).map(|iteration| NodeHistory {
            node_id: "node".into(),
            iteration,
            duration_ms: None,
            usage: None,
            decision: None,
            failure: None,
            nothing_found: false,
            unanswered: false,
        });
        let result = project(RunState::Running, nodes, 2);
        assert_eq!(result.nodes.len(), 2);
        assert!(result.truncated);
        let empty = project(RunState::Queued, std::iter::empty(), 0);
        assert!(!empty.truncated);
        let omitted = project(
            RunState::Queued,
            [NodeHistory {
                node_id: "n".into(),
                iteration: 0,
                duration_ms: None,
                usage: None,
                decision: None,
                failure: None,
                nothing_found: false,
                unanswered: false,
            }],
            0,
        );
        assert!(omitted.truncated);
    }
}
