//! Pure output coverage over a caller-provided complete control-flow projection.

use super::{scope::Type, shape::Diagnostic};
use std::collections::{BTreeMap, BTreeSet};

pub struct Declared<'a> {
    pub name: &'a str,
    pub value_type: Type,
    pub optional: bool,
    pub path: &'a str,
}

pub enum Action<'a> {
    Write {
        name: &'a str,
        value_type: Type,
        path: &'a str,
        step_id: &'a str,
    },
    Branch(&'a [&'a [Action<'a>]]),
    Loop(&'a [Action<'a>]),
}

/// Check types of writes and whether every supplied route writes each required output.
/// The caller must supply all successful routes and run expression typing separately; an empty
/// branch is rejected because it cannot establish coverage. A loop can execute zero times.
pub fn check(declared: &[Declared<'_>], actions: &[Action<'_>]) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    let mut known = BTreeMap::new();
    for output in declared {
        if known.insert(output.name, output).is_some() {
            errors.push(Diagnostic {
                code: "duplicate_output",
                path: output.path.into(),
                step_id: None,
                message: format!("duplicate output {:?}", output.name),
            });
        }
    }
    let written = walk(actions, BTreeSet::new(), &known, &mut errors);
    for output in declared {
        if !output.optional && !written.contains(output.name) {
            errors.push(Diagnostic {
                code: "output_not_on_every_route",
                path: output.path.into(),
                step_id: None,
                message: format!(
                    "required output {:?} is not written on every route",
                    output.name
                ),
            });
        }
    }
    errors
}

fn walk<'a>(
    actions: &[Action<'a>],
    mut written: BTreeSet<&'a str>,
    known: &BTreeMap<&str, &Declared<'_>>,
    errors: &mut Vec<Diagnostic>,
) -> BTreeSet<&'a str> {
    for action in actions {
        match action {
            Action::Write {
                name,
                value_type,
                path,
                step_id,
            } => match known.get(name) {
                None => errors.push(Diagnostic {
                    code: "unknown_output",
                    path: (*path).into(),
                    step_id: Some((*step_id).into()),
                    message: format!("output {name:?} is not declared"),
                }),
                Some(output) if !compatible(value_type, &output.value_type) => {
                    errors.push(Diagnostic {
                        code: "output_type_mismatch",
                        path: (*path).into(),
                        step_id: Some((*step_id).into()),
                        message: format!("output {name:?} has incompatible type"),
                    })
                }
                Some(_) => {
                    written.insert(name);
                }
            },
            Action::Branch(arms) => {
                if arms.is_empty() {
                    errors.push(Diagnostic {
                        code: "empty_branch",
                        path: String::new(),
                        step_id: None,
                        message: "cannot prove coverage without branches".into(),
                    });
                } else {
                    let mut results = arms
                        .iter()
                        .map(|arm| walk(arm, written.clone(), known, errors));
                    let mut intersection = results.next().unwrap_or_default();
                    for result in results {
                        intersection.retain(|name| result.contains(name));
                    }
                    written = intersection;
                }
            }
            Action::Loop(body) => {
                let _ = walk(body, written.clone(), known, errors);
            }
        }
    }
    written
}

/// Integer values can be used where a JSON Schema number is expected.
pub fn compatible(actual: &Type, expected: &Type) -> bool {
    match (actual, expected) {
        (Type::Object | Type::Unsupported | Type::N0(_), _)
        | (_, Type::Object | Type::Unsupported | Type::N0(_)) => false,
        (Type::Array(a), Type::Array(b)) => compatible(a, b) && a == b,
        (Type::Integer, Type::Number) => true,
        _ => actual == expected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_counterexamples_have_locations() {
        let declared = [Declared {
            name: "matched",
            value_type: Type::Boolean,
            optional: false,
            path: "/outputs/matched",
        }];
        let yes = [Action::Write {
            name: "matched",
            value_type: Type::Boolean,
            path: "/steps/0/yes/0",
            step_id: "yes",
        }];
        let no = [Action::Write {
            name: "matched",
            value_type: Type::String,
            path: "/steps/0/no/0",
            step_id: "no",
        }];
        let arms: &[&[Action<'_>]] = &[&yes, &no];
        let errors = check(&declared, &[Action::Branch(arms)]);
        assert_eq!(
            errors
                .iter()
                .map(|d| (d.code, d.path.as_str(), d.step_id.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("output_type_mismatch", "/steps/0/no/0", Some("no")),
                ("output_not_on_every_route", "/outputs/matched", None)
            ]
        );
    }

    #[test]
    fn every_branch_must_write_and_loop_alone_never_proves_coverage() {
        let declared = [Declared {
            name: "count",
            value_type: Type::Number,
            optional: false,
            path: "/outputs/count",
        }];
        let write = [Action::Write {
            name: "count",
            value_type: Type::Integer,
            path: "/write",
            step_id: "s",
        }];
        let empty: &[Action<'_>] = &[];
        let both: &[&[Action<'_>]] = &[&write, &write];
        let one: &[&[Action<'_>]] = &[&write, empty];
        assert!(check(&declared, &[Action::Branch(both)]).is_empty());
        assert_eq!(
            check(&declared, &[Action::Branch(one)])[0].code,
            "output_not_on_every_route"
        );
        assert_eq!(
            check(&declared, &[Action::Loop(&write)])[0].code,
            "output_not_on_every_route"
        );
        assert!(
            check(
                &declared,
                &[
                    Action::Write {
                        name: "count",
                        value_type: Type::Integer,
                        path: "/write",
                        step_id: "s"
                    },
                    Action::Loop(&write)
                ]
            )
            .is_empty()
        );
    }

    #[test]
    fn unmodelled_schema_types_cannot_be_accepted_as_equal() {
        for value in [
            Type::Object,
            Type::Unsupported,
            Type::Array(Box::new(Type::Object)),
        ] {
            assert!(!compatible(&value, &value));
        }
        assert!(!compatible(
            &Type::Array(Box::new(Type::Integer)),
            &Type::Array(Box::new(Type::Number))
        ));
    }
}
