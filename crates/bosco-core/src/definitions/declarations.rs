//! Checks declarations against a caller-supplied authoritative catalogue snapshot.

use super::shape::Diagnostic;

pub(crate) struct Location<'a> {
    pub path: &'a str,
    pub step_id: Option<&'a str>,
}

pub(crate) struct Actuator<'a> {
    pub tool: &'a str,
    pub location: Location<'a>,
}

pub(crate) struct Subscription<'a> {
    /// Exact versioned kind, checked against the supplied approved catalogue.
    pub kind: &'a str,
    pub location: Location<'a>,
}

pub(crate) struct LoopLimit<'a> {
    pub maximum: Option<u64>,
    pub location: Location<'a>,
}
pub(crate) struct ModelLimit<'a> {
    pub budget: Option<u64>,
    pub model: &'a str,
    pub location: Location<'a>,
}

pub struct Catalogue<'a> {
    pub declared_tools: &'a [&'a str],
    pub authorized_tools: &'a [&'a str],
    pub approved_kinds: &'a [&'a str],
    pub priced_models: &'a [&'a str],
}

/// Does not authenticate the snapshot, fully validate kind grammar or prove projection completeness.
pub fn check(
    actuators: &[Actuator<'_>],
    subscriptions: &[Subscription<'_>],
    loops: &[LoopLimit<'_>],
    models: &[ModelLimit<'_>],
    catalogue: &Catalogue<'_>,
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
        if !catalogue.declared_tools.contains(&actuator.tool) {
            push(
                &mut errors,
                "undeclared_actuator",
                &actuator.location,
                format!("tool {:?} is not declared", actuator.tool),
            );
        }
        if !catalogue.authorized_tools.contains(&actuator.tool) {
            push(
                &mut errors,
                "unauthorized_actuator",
                &actuator.location,
                format!("tool {:?} lacks a workflow right", actuator.tool),
            );
        }
    }
    for (index, subscription) in subscriptions.iter().enumerate() {
        // One subscription per kind: the engine keys subscriptions by (kind, version, workflow),
        // so a second entry would fail at activation instead of here.
        if subscriptions[..index]
            .iter()
            .any(|earlier| earlier.kind == subscription.kind)
        {
            push(
                &mut errors,
                "duplicate_subscription",
                &subscription.location,
                format!("event kind {:?} is already subscribed", subscription.kind),
            );
            continue;
        }
        let versioned = subscription
            .kind
            .rsplit_once('@')
            .is_some_and(|(name, version)| {
                !name.is_empty()
                    && !version.is_empty()
                    && version.bytes().all(|b| b.is_ascii_digit())
                    && version.bytes().any(|b| b != b'0')
            });
        if !versioned || !catalogue.approved_kinds.contains(&subscription.kind) {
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
        if !catalogue.priced_models.contains(&model.model) {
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
                location: loc("/steps/0"),
            }],
            &[Subscription {
                kind: "mail.received",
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
                model: "local",
                location: loc("/steps/2"),
            }],
            &Catalogue {
                declared_tools: &[],
                authorized_tools: &[],
                approved_kinds: &["mail.received"],
                priced_models: &[],
            },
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
                location: loc("/tool"),
            }],
            &[Subscription {
                kind: "mail.received@1",
                location: loc("/subscription"),
            }],
            &[LoopLimit {
                maximum: Some(1),
                location: loc("/loop"),
            }],
            &[ModelLimit {
                budget: Some(1),
                model: "local",
                location: loc("/model"),
            }],
            &Catalogue {
                declared_tools: &["mail"],
                authorized_tools: &["mail"],
                approved_kinds: &["mail.received@1"],
                priced_models: &["local"],
            },
        );
        assert!(errors.is_empty());
    }

    #[test]
    fn exact_catalogue_membership_does_not_widen_authority() {
        let catalogue = Catalogue {
            declared_tools: &["read"],
            authorized_tools: &["send"],
            approved_kinds: &["mail.received", "mail.received@1"],
            priced_models: &[],
        };
        let errors = check(
            &[
                Actuator {
                    tool: "read",
                    location: loc("/read"),
                },
                Actuator {
                    tool: "send",
                    location: loc("/send"),
                },
            ],
            &[
                Subscription {
                    kind: "mail.received",
                    location: loc("/bare"),
                },
                Subscription {
                    kind: "mail.received@2",
                    location: loc("/v2"),
                },
            ],
            &[],
            &[],
            &catalogue,
        );
        assert_eq!(
            errors
                .iter()
                .map(|e| (e.code, e.path.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("unauthorized_actuator", "/read"),
                ("undeclared_actuator", "/send"),
                ("unapproved_subscription", "/bare"),
                ("unapproved_subscription", "/v2")
            ]
        );
    }

    #[test]
    fn a_kind_subscribed_twice_is_refused_at_its_second_entry() {
        let sub = |path| Subscription {
            kind: "mail.received@1",
            location: Location {
                path,
                step_id: None,
            },
        };
        let errors = check(
            &[],
            &[
                sub("/subscribe/0/event"),
                sub("/subscribe/1/event"),
                sub("/subscribe/2/event"),
            ],
            &[],
            &[],
            &Catalogue {
                declared_tools: &[],
                authorized_tools: &[],
                approved_kinds: &["mail.received@1"],
                priced_models: &[],
            },
        );
        assert_eq!(
            errors
                .iter()
                .map(|e| (e.code, e.path.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("duplicate_subscription", "/subscribe/1/event"),
                ("duplicate_subscription", "/subscribe/2/event")
            ]
        );
    }
}
