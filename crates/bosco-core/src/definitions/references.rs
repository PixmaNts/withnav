//! Rules over a complete caller-supplied workflow graph, not JSON document validation.

use super::shape::Diagnostic;
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub struct Workflow<'a> {
    pub id: &'a str,
    pub queued: bool,
    pub calls: &'a [Call<'a>],
}

#[derive(Debug)]
pub struct Call<'a> {
    pub target: &'a str,
    /// JSON Pointer of the call target in the supplied definition.
    pub path: &'a str,
    pub step_id: &'a str,
}

/// Reject queued recursion and paths deeper than five calls. The graph must include all affected
/// callers and callees, including the candidate, with concurrent versions conservatively projected.
/// It cannot verify completeness or validate expressions; duplicate IDs are an input-contract error.
pub(crate) fn check_calls(workflows: &[Workflow<'_>]) -> Vec<Diagnostic> {
    let mut graph = HashMap::new();
    let mut errors = Vec::new();
    for workflow in workflows {
        if graph.insert(workflow.id, workflow).is_some() {
            errors.push(Diagnostic {
                code: "duplicate_workflow",
                path: String::new(),
                step_id: None,
                message: format!("duplicate workflow {:?}", workflow.id),
            });
        }
    }
    if !errors.is_empty() {
        return errors;
    }
    for workflow in workflows {
        for call in workflow.calls {
            if !graph.contains_key(call.target) {
                errors.push(Diagnostic {
                    code: "unknown_workflow",
                    path: call.path.into(),
                    step_id: Some(call.step_id.into()),
                    message: format!(
                        "workflow {:?} calls unknown workflow {:?}",
                        workflow.id, call.target
                    ),
                });
            }
        }
    }
    if !errors.is_empty() {
        return errors;
    }
    let mut reported = HashSet::new();
    for origin in workflows {
        let mut pending = vec![(origin.id, 0_u8)];
        let mut visited = HashSet::new();
        while let Some((current, depth)) = pending.pop() {
            if !visited.insert((current, depth)) {
                continue;
            }
            for call in graph[current].calls {
                let next_depth = depth + 1;
                let target = graph[call.target];
                if origin.queued
                    && call.target == origin.id
                    && reported.insert(("queued_call_cycle", current, call.path))
                {
                    errors.push(Diagnostic {
                        code: "queued_call_cycle",
                        path: call.path.into(),
                        step_id: Some(call.step_id.into()),
                        message: format!("workflow {current:?} calls into a cycle returning to queued workflow {:?}", origin.id),
                    });
                }
                if next_depth > 5 {
                    if reported.insert(("call_depth_exceeded", current, call.path)) {
                        errors.push(Diagnostic {
                            code: "call_depth_exceeded",
                            path: call.path.into(),
                            step_id: Some(call.step_id.into()),
                            message: format!(
                                "call in workflow {current:?} exceeds five calls from {:?}",
                                origin.id
                            ),
                        });
                    }
                } else {
                    pending.push((target.id, next_depth));
                }
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_call_cycle_is_rejected() {
        let a_calls = [Call {
            target: "b",
            path: "/a/steps/0/call",
            step_id: "a_call",
        }];
        let b_calls = [Call {
            target: "a",
            path: "/b/steps/0/call",
            step_id: "b_call",
        }];
        let graph = [
            Workflow {
                id: "a",
                queued: true,
                calls: &a_calls,
            },
            Workflow {
                id: "b",
                queued: false,
                calls: &b_calls,
            },
        ];
        let errors = check_calls(&graph);
        assert!(errors.iter().any(|e| e.code == "queued_call_cycle"
            && e.path == "/b/steps/0/call"
            && e.step_id.as_deref() == Some("b_call")));
        let self_call = [Call {
            target: "a",
            path: "/a/call",
            step_id: "self",
        }];
        assert!(
            check_calls(&[Workflow {
                id: "a",
                queued: true,
                calls: &self_call
            }])
            .iter()
            .any(|e| e.code == "queued_call_cycle")
        );
    }

    #[test]
    fn call_depth_boundary_and_missing_targets() {
        let edges: Vec<_> = ["b", "c", "d", "e", "f", "g"]
            .iter()
            .enumerate()
            .map(|(i, target)| Call {
                target,
                path: ["/a", "/b", "/c", "/d", "/e", "/f"][i],
                step_id: "call",
            })
            .collect();
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        let graph: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, id)| Workflow {
                id,
                queued: false,
                calls: if i < edges.len() {
                    &edges[i..i + 1]
                } else {
                    &[]
                },
            })
            .collect();
        assert!(
            check_calls(&graph)
                .iter()
                .any(|e| e.code == "call_depth_exceeded" && e.path == "/f")
        );
        assert!(check_calls(&graph[1..]).is_empty());
        let errors = check_calls(&graph[..6]);
        assert_eq!(errors[0].code, "unknown_workflow");
        assert_eq!(errors[0].path, "/f");
    }

    #[test]
    fn duplicated_and_parallel_cycles_cannot_look_valid() {
        let duplicated = [
            Workflow {
                id: "x",
                queued: false,
                calls: &[],
            },
            Workflow {
                id: "x",
                queued: true,
                calls: &[],
            },
        ];
        assert_eq!(check_calls(&duplicated)[0].code, "duplicate_workflow");
        let calls = [Call {
            target: "x",
            path: "/call",
            step_id: "s",
        }];
        let errors = check_calls(&[Workflow {
            id: "x",
            queued: false,
            calls: &calls,
        }]);
        assert!(errors.iter().any(|e| e.code == "call_depth_exceeded"));
        assert!(!errors.iter().any(|e| e.code == "queued_call_cycle"));
    }

    #[test]
    fn queued_cycle_is_detected_when_queue_is_not_graph_start() {
        let a = [Call {
            target: "b",
            path: "/steps/0/call",
            step_id: "ab",
        }];
        let b = [Call {
            target: "a",
            path: "/steps/0/call",
            step_id: "ba",
        }];
        let errors = check_calls(&[
            Workflow {
                id: "a",
                queued: false,
                calls: &a,
            },
            Workflow {
                id: "b",
                queued: true,
                calls: &b,
            },
        ]);
        assert!(errors.iter().any(|d| d.code == "queued_call_cycle"
            && d.step_id.as_deref() == Some("ab")
            && d.message.contains("\"b\"")));
    }

    #[test]
    fn deeper_diamond_path_is_not_skipped() {
        let a = [
            Call {
                target: "b",
                path: "/long",
                step_id: "long",
            },
            Call {
                target: "d",
                path: "/short",
                step_id: "short",
            },
        ];
        let b = [Call {
            target: "c",
            path: "/b",
            step_id: "b",
        }];
        let c = [Call {
            target: "d",
            path: "/c",
            step_id: "c",
        }];
        let d = [Call {
            target: "e",
            path: "/d",
            step_id: "d",
        }];
        let e = [Call {
            target: "f",
            path: "/e",
            step_id: "e",
        }];
        let f = [Call {
            target: "g",
            path: "/f",
            step_id: "f",
        }];
        let graph = [
            Workflow {
                id: "a",
                queued: false,
                calls: &a,
            },
            Workflow {
                id: "b",
                queued: false,
                calls: &b,
            },
            Workflow {
                id: "c",
                queued: false,
                calls: &c,
            },
            Workflow {
                id: "d",
                queued: false,
                calls: &d,
            },
            Workflow {
                id: "e",
                queued: false,
                calls: &e,
            },
            Workflow {
                id: "f",
                queued: false,
                calls: &f,
            },
            Workflow {
                id: "g",
                queued: false,
                calls: &[],
            },
        ];
        assert!(
            check_calls(&graph)
                .iter()
                .any(|d| d.code == "call_depth_exceeded"
                    && d.path == "/f"
                    && d.message.contains("\"a\""))
        );
    }

    #[test]
    fn long_cycles_are_rejected_even_when_depth_cut_precedes_cycle_closure() {
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        for size in [6, 7] {
            let calls: Vec<_> = (0..size)
                .map(|i| Call {
                    target: names[(i + 1) % size],
                    path: "/call",
                    step_id: "call",
                })
                .collect();
            let graph: Vec<_> = (0..size)
                .map(|i| Workflow {
                    id: names[i],
                    queued: i == 0,
                    calls: &calls[i..i + 1],
                })
                .collect();
            let errors = check_calls(&graph);
            assert!(errors.iter().any(|e| e.code == "call_depth_exceeded"));
            assert_eq!(
                errors.iter().any(|e| e.code == "queued_call_cycle"),
                size == 6
            );
        }
    }
}
