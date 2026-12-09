//! Checks declarations against a caller-supplied authoritative catalogue snapshot.

use super::shape::Diagnostic;

pub struct Location<'a> {
    pub path: &'a str,
    pub step_id: Option<&'a str>,
}

pub struct Actuator<'a> {
    pub tool: &'a str,
    pub declared: bool,
    pub authorized: bool,
    pub location: Location<'a>,
}

pub struct Subscription<'a> {
    /// Exact versioned kind; the caller resolves this against approved definitions.
    pub kind: &'a str,
    pub approved: bool,
    pub location: Location<'a>,
}

pub struct LoopLimit<'a> {
    pub maximum: Option<u64>,
    pub location: Location<'a>,
}
pub struct ModelLimit<'a> {
    pub budget: Option<u64>,
    pub model_priced: bool,
    pub location: Location<'a>,
}

/// Does not authenticate the snapshot, check the kind grammar or prove the projection complete.
pub fn check(
    actuators: &[Actuator<'_>],
    subscriptions: &[Subscription<'_>],
    loops: &[LoopLimit<'_>],
    models: &[ModelLimit<'_>],
) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    fn push(
        errors: &mut Vec<Diagnostic>,
        code: &'static str,
        location: &Location<'_>,
        message: String,
    ) {
        errors.push(Diagnostic {
            code,
            path: location.path.into(),
            step_id: location.step_id.map(str::to_owned),
            message,
        });
    }
    for actuator in actuators {
        if !actuator.declared {
            push(
                &mut errors,
                "undeclared_actuator",
                &actuator.location,
                format!("tool {:?} is not declared", actuator.tool),
            );
        }
        if !actuator.authorized {
            push(
                &mut errors,
                "unauthorized_actuator",
                &actuator.location,
                format!("tool {:?} lacks a workflow right", actuator.tool),
            );
        }
    }
    for subscription in subscriptions {
        if !subscription.approved {
            push(
                &mut errors,
                "unapproved_subscription",
                &subscription.location,
                format!(
                    "event kind {:?} is not an approved exact version",
                    subscription.kind
                ),
            );
        }
    }
    for limit in loops {
        if limit.maximum.is_none() {
            push(
                &mut errors,
                "missing_loop_maximum",
                &limit.location,
                "loop requires a maximum".into(),
            );
        }
    }
    for model in models {
        if model.budget.is_none() {
            push(
                &mut errors,
                "missing_model_budget",
                &model.location,
                "model step requires a budget".into(),
            );
        }
        if !model.model_priced {
            push(
                &mut errors,
                "unpriced_model",
                &model.location,
                "model must have a known price".into(),
            );
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(path: &str) -> Location<'_> {
        Location {
            path,
            step_id: Some("s"),
        }
    }
    #[test]
    fn validation_counterexamples_have_locations() {
        let errors = check(
            &[Actuator {
                tool: "mail",
                declared: false,
                authorized: false,
                location: loc("/steps/0"),
            }],
            &[Subscription {
                kind: "mail.received",
                approved: false,
                location: Location {
                    path: "/subscribe/0",
                    step_id: None,
                },
            }],
            &[LoopLimit {
                maximum: None,
                location: loc("/steps/1"),
            }],
            &[ModelLimit {
                budget: None,
                model_priced: false,
                location: loc("/steps/2"),
            }],
        );
        assert_eq!(
            errors
                .iter()
                .map(|e| (e.code, e.path.as_str(), e.step_id.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("undeclared_actuator", "/steps/0", Some("s")),
                ("unauthorized_actuator", "/steps/0", Some("s")),
                ("unapproved_subscription", "/subscribe/0", None),
                ("missing_loop_maximum", "/steps/1", Some("s")),
                ("missing_model_budget", "/steps/2", Some("s")),
                ("unpriced_model", "/steps/2", Some("s"))
            ]
        );
    }
    #[test]
    fn declared_inputs_pass_only_with_catalogue_confirmation() {
        let errors = check(
            &[Actuator {
                tool: "mail",
                declared: true,
                authorized: true,
                location: loc("/tool"),
            }],
            &[Subscription {
                kind: "mail.received@1",
                approved: true,
                location: loc("/subscription"),
            }],
            &[LoopLimit {
                maximum: Some(0),
                location: loc("/loop"),
            }],
            &[ModelLimit {
                budget: Some(0),
                model_priced: true,
                location: loc("/model"),
            }],
        );
        assert!(errors.is_empty());
    }
}
