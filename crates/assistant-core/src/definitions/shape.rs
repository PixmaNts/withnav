//! Checks on a temporary, schema-adapter-provided step tree, not definition validation.
//! The integrator must supply the complete tree, reserved IDs and registered executors;
//! schema, N0 expressions, lexical scope and approval remain separate checks.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    /// JSON Pointer supplied by the adapter.
    pub path: String,
    pub step_id: Option<String>,
    pub message: String,
}

#[derive(Debug)]
pub struct Step<'a> {
    pub path: &'a str,
    /// An empty ID represents a missing ID; the adapter owns ID syntax validation.
    pub id: &'a str,
    pub kind: &'a str,
    pub outcomes: Outcomes<'a>,
    /// All nested branches, loop bodies and failure paths must be included.
    pub children: &'a [Step<'a>],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    None,
    Decision,
    Ask,
    FindTasks,
    Extension,
}

#[derive(Debug)]
pub enum Outcomes<'a> {
    None,
    Decision {
        branches: &'a [&'a str],
        path: &'a str,
    },
    Ask {
        options: &'a [&'a str],
        answers: &'a [&'a str],
        refused: bool,
        path: &'a str,
    },
    FindTasks {
        outcomes: &'a [&'a str],
        path: &'a str,
    },
    Extension {
        refused: bool,
        purpose: bool,
        path: &'a str,
    },
}

impl Outcomes<'_> {
    fn kind(&self) -> OutcomeKind {
        match self {
            Self::None => OutcomeKind::None,
            Self::Decision { .. } => OutcomeKind::Decision,
            Self::Ask { .. } => OutcomeKind::Ask,
            Self::FindTasks { .. } => OutcomeKind::FindTasks,
            Self::Extension { .. } => OutcomeKind::Extension,
        }
    }
}

/// The executor registry supplies one outcome kind for each supported step kind.
#[derive(Debug)]
pub struct Policy<'a> {
    pub supported_kinds: &'a [(&'a str, OutcomeKind)],
    pub reserved_ids: &'a [&'a str],
}

/// No diagnostics only means these tree checks passed; it does not authorize execution.
pub fn check(steps: &[Step<'_>], policy: &Policy<'_>) -> Vec<Diagnostic> {
    let mut result = Vec::new();
    let mut ids = HashSet::new();
    let mut pending: Vec<_> = steps.iter().rev().collect();
    while let Some(step) = pending.pop() {
        let mut emit = |code, path: &str, message: String| {
            result.push(Diagnostic {
                code,
                path: path.to_owned(),
                step_id: (!step.id.is_empty()).then(|| step.id.to_owned()),
                message,
            });
        };
        if step.id.is_empty() {
            emit("missing_step_id", step.path, "step ID is required".into());
        } else if policy.reserved_ids.contains(&step.id) {
            emit("reserved_step_id", step.path, "step ID is reserved".into());
        }
        if !step.id.is_empty() && !ids.insert(step.id) {
            emit(
                "duplicate_step_id",
                step.path,
                "step ID must be unique".into(),
            );
        }
        match policy
            .supported_kinds
            .iter()
            .find(|(kind, _)| *kind == step.kind)
        {
            None => emit(
                "unsupported_step_kind",
                step.path,
                "step kind is not supported by the executor".into(),
            ),
            Some((_, expected)) if *expected != step.outcomes.kind() => emit(
                "outcome_kind_mismatch",
                step.path,
                "step outcomes do not match its kind".into(),
            ),
            Some(_) => {}
        }
        match &step.outcomes {
            Outcomes::None => {}
            Outcomes::Decision { branches, path } => {
                if !branches.contains(&"unsure") {
                    emit(
                        "missing_unsure",
                        path,
                        "decision requires an unsure branch".into(),
                    );
                }
            }
            Outcomes::Ask {
                options,
                answers,
                refused,
                path,
            } => {
                for option in *options {
                    if !answers.contains(option) {
                        emit(
                            "missing_answer",
                            path,
                            format!("missing answer branch for option {option:?}"),
                        );
                    }
                }
                if !refused {
                    emit(
                        "missing_refusal",
                        path,
                        "request requires a refusal branch".into(),
                    );
                }
            }
            Outcomes::FindTasks { outcomes, path } => {
                for required in ["none", "one", "several"] {
                    if !outcomes.contains(&required) {
                        emit(
                            "missing_match_outcome",
                            path,
                            format!("missing task-search branch {required:?}"),
                        );
                    }
                }
            }
            Outcomes::Extension {
                refused,
                purpose,
                path,
            } => {
                if !refused {
                    emit(
                        "missing_refusal",
                        path,
                        "extension requires a refusal branch".into(),
                    );
                }
                if !purpose {
                    emit(
                        "missing_purpose",
                        path,
                        "extension requires a declared purpose".into(),
                    );
                }
            }
        }
        pending.extend(step.children.iter().rev());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step<'a>(
        path: &'a str,
        id: &'a str,
        kind: &'a str,
        outcomes: Outcomes<'a>,
        children: &'a [Step<'a>],
    ) -> Step<'a> {
        Step {
            path,
            id,
            kind,
            outcomes,
            children,
        }
    }

    #[test]
    fn unique_and_reserved_step_ids() {
        let nested = [step("/steps/0/then/0", "same", "leaf", Outcomes::None, &[])];
        let steps = [
            step("/steps/0", "same", "branch", Outcomes::None, &nested),
            step("/steps/1", "event", "leaf", Outcomes::None, &[]),
            step("/steps/2", "", "leaf", Outcomes::None, &[]),
        ];
        let policy = Policy {
            supported_kinds: &[("leaf", OutcomeKind::None), ("branch", OutcomeKind::None)],
            reserved_ids: &["event"],
        };
        let errors = check(&steps, &policy);
        assert_eq!(
            errors
                .iter()
                .map(|d| (d.code, d.path.as_str(), d.step_id.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("duplicate_step_id", "/steps/0/then/0", Some("same")),
                ("reserved_step_id", "/steps/1", Some("event")),
                ("missing_step_id", "/steps/2", None)
            ]
        );
    }

    #[test]
    fn validation_counterexamples_have_locations() {
        let child = [step(
            "/steps/0/child",
            "nested",
            "decision",
            Outcomes::Decision {
                branches: &["yes"],
                path: "/steps/0/child/answers",
            },
            &[],
        )];
        let steps = [
            step("/steps/0", "parent", "branch", Outcomes::None, &child),
            step(
                "/steps/1",
                "request",
                "ask",
                Outcomes::Ask {
                    options: &["approve"],
                    answers: &[],
                    refused: false,
                    path: "/steps/1/ask",
                },
                &[],
            ),
            step(
                "/steps/2",
                "search",
                "find",
                Outcomes::FindTasks {
                    outcomes: &[],
                    path: "/steps/2/find",
                },
                &[],
            ),
            step(
                "/steps/3",
                "ext",
                "extension",
                Outcomes::Extension {
                    refused: false,
                    purpose: false,
                    path: "/steps/3/extension",
                },
                &[],
            ),
            step("/steps/4", "future", "unsupported", Outcomes::None, &[]),
            step("/steps/5", "bad", "decision", Outcomes::None, &[]),
        ];
        let policy = Policy {
            supported_kinds: &[
                ("branch", OutcomeKind::None),
                ("decision", OutcomeKind::Decision),
                ("ask", OutcomeKind::Ask),
                ("find", OutcomeKind::FindTasks),
                ("extension", OutcomeKind::Extension),
            ],
            reserved_ids: &[],
        };
        let errors = check(&steps, &policy);
        let actual: Vec<_> = errors
            .iter()
            .map(|d| (d.code, d.path.as_str(), d.step_id.as_deref()))
            .collect();
        assert_eq!(
            actual,
            vec![
                ("missing_unsure", "/steps/0/child/answers", Some("nested")),
                ("missing_answer", "/steps/1/ask", Some("request")),
                ("missing_refusal", "/steps/1/ask", Some("request")),
                ("missing_match_outcome", "/steps/2/find", Some("search")),
                ("missing_match_outcome", "/steps/2/find", Some("search")),
                ("missing_match_outcome", "/steps/2/find", Some("search")),
                ("missing_refusal", "/steps/3/extension", Some("ext")),
                ("missing_purpose", "/steps/3/extension", Some("ext")),
                ("unsupported_step_kind", "/steps/4", Some("future")),
                ("outcome_kind_mismatch", "/steps/5", Some("bad"))
            ]
        );
        assert!(errors[1].message.contains("approve"));
        for (error, name) in errors[3..6].iter().zip(["none", "one", "several"]) {
            assert!(error.message.contains(name));
        }
    }

    #[test]
    fn complete_tree_checks_do_not_imply_definition_validity() {
        let steps = [
            step(
                "/0",
                "a",
                "decision",
                Outcomes::Decision {
                    branches: &["yes", "unsure"],
                    path: "/answers",
                },
                &[],
            ),
            step(
                "/1",
                "b",
                "ask",
                Outcomes::Ask {
                    options: &["approve"],
                    answers: &["approve"],
                    refused: true,
                    path: "/ask",
                },
                &[],
            ),
            step(
                "/2",
                "c",
                "find",
                Outcomes::FindTasks {
                    outcomes: &["none", "one", "several"],
                    path: "/find",
                },
                &[],
            ),
            step(
                "/3",
                "d",
                "extension",
                Outcomes::Extension {
                    refused: true,
                    purpose: true,
                    path: "/extension",
                },
                &[],
            ),
        ];
        let policy = Policy {
            supported_kinds: &[
                ("decision", OutcomeKind::Decision),
                ("ask", OutcomeKind::Ask),
                ("find", OutcomeKind::FindTasks),
                ("extension", OutcomeKind::Extension),
            ],
            reserved_ids: &[],
        };
        assert!(check(&steps, &policy).is_empty());
        assert!(check(&[], &policy).is_empty());
        assert_eq!(
            check(
                &steps,
                &Policy {
                    supported_kinds: &[],
                    reserved_ids: &[]
                }
            )
            .len(),
            4
        );
    }
}
