//! Lexical visibility over a schema-adapter-provided control-flow tree.
//! This is not a document validator: the adapter must enumerate every executable path.

use super::shape::Diagnostic;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Boolean,
    Integer,
    Number,
    String,
    Object,
    Array(Box<Type>),
    Null,
}

/// Scope of known values for the independent N0 expression checker.
pub type Scope = BTreeMap<String, Type>;

pub struct Expression<'a> {
    pub text: &'a str,
    pub path: &'a str,
    pub step_id: &'a str,
}

/// An N0 checker must return diagnostics when it cannot validate an expression; no default
/// implementation is provided. Its diagnostics use the expression's document path and step ID.
pub trait ExpressionChecker {
    fn check(&self, expression: &Expression<'_>, visible: &Scope) -> Vec<Diagnostic>;
}

pub enum Operation<'a> {
    Expression(Expression<'a>),
    /// Result becomes visible only after the step producing it has completed.
    Define {
        name: &'a str,
        value_type: Type,
    },
    /// Every possible branch must be supplied, including refusal and failure paths.
    Branch {
        arms: &'a [&'a [Operation<'a>]],
    },
    /// Loop-local results are lists after the loop, including for zero iterations.
    Loop {
        body: &'a [Operation<'a>],
    },
}

/// Traverse operations in execution order and return diagnostics and the resulting scope.
/// A branch result is visible afterwards only when every arm defines the same name and type.
pub fn check(
    operations: &[Operation<'_>],
    initial: &Scope,
    expressions: &dyn ExpressionChecker,
) -> (Scope, Vec<Diagnostic>) {
    let mut scope = initial.clone();
    let mut errors = Vec::new();
    for op in operations {
        match op {
            Operation::Expression(expr) => errors.extend(expressions.check(expr, &scope)),
            Operation::Define { name, value_type } => {
                scope.insert((*name).into(), value_type.clone());
            }
            Operation::Branch { arms } => {
                let mut results = Vec::new();
                for arm in *arms {
                    let (result, nested) = check(arm, &scope, expressions);
                    errors.extend(nested);
                    results.push(result);
                }
                if let Some(first) = results.first() {
                    let common: BTreeSet<_> = first
                        .keys()
                        .filter(|key| {
                            !scope.contains_key(*key)
                                && results
                                    .iter()
                                    .all(|result| result.get(*key) == first.get(*key))
                        })
                        .cloned()
                        .collect();
                    for key in common {
                        scope.insert(key.clone(), first[&key].clone());
                    }
                }
            }
            Operation::Loop { body } => {
                let (result, nested) = check(body, &scope, expressions);
                errors.extend(nested);
                for (name, value_type) in result {
                    scope
                        .entry(name)
                        .or_insert_with(|| Type::Array(Box::new(value_type)));
                }
            }
        }
    }
    (scope, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Names;
    impl ExpressionChecker for Names {
        fn check(&self, expression: &Expression<'_>, visible: &Scope) -> Vec<Diagnostic> {
            if visible.contains_key(expression.text) {
                vec![]
            } else {
                vec![Diagnostic {
                    code: "not_in_scope",
                    path: expression.path.into(),
                    step_id: Some(expression.step_id.into()),
                    message: "reference is not visible".into(),
                }]
            }
        }
    }

    fn expr(name: &'static str, path: &'static str) -> Operation<'static> {
        Operation::Expression(Expression {
            text: name,
            path,
            step_id: "consumer",
        })
    }
    fn define(name: &'static str, value_type: Type) -> Operation<'static> {
        Operation::Define { name, value_type }
    }

    #[test]
    fn validation_counterexamples_have_locations() {
        let left = [
            define("left", Type::String),
            define("common", Type::Boolean),
        ];
        let right = [define("common", Type::Boolean)];
        let branches: &[&[Operation<'_>]] = &[&left, &right];
        let loop_body = [define("row", Type::Integer)];
        let ops = [
            expr("later", "/steps/0/input"),
            define("later", Type::String),
            Operation::Branch { arms: branches },
            expr("left", "/steps/2/input"),
            expr("common", "/steps/3/input"),
            Operation::Loop { body: &loop_body },
            expr("row", "/steps/5/input"),
        ];
        let (scope, diagnostics) = check(&ops, &Scope::new(), &Names);
        assert_eq!(
            diagnostics
                .iter()
                .map(|e| (e.code, e.path.as_str(), e.step_id.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("not_in_scope", "/steps/0/input", Some("consumer")),
                ("not_in_scope", "/steps/2/input", Some("consumer"))
            ]
        );
        assert_eq!(
            scope.get("row"),
            Some(&Type::Array(Box::new(Type::Integer)))
        );
        assert_eq!(scope.get("common"), Some(&Type::Boolean));
    }

    #[test]
    fn branch_type_mismatch_and_empty_branch_do_not_leak_values() {
        let a = [define("v", Type::String)];
        let b = [define("v", Type::Integer)];
        let arms: &[&[Operation<'_>]] = &[&a, &b];
        let ops = [Operation::Branch { arms }, expr("v", "/v")];
        let (_, errors) = check(&ops, &Scope::new(), &Names);
        assert_eq!(errors.len(), 1);
        let empty: &[&[Operation<'_>]] = &[];
        let (_, errors) = check(
            &[Operation::Branch { arms: empty }, expr("v", "/v")],
            &Scope::new(),
            &Names,
        );
        assert_eq!(errors.len(), 1);
    }
}
