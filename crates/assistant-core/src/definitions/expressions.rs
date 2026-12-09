//! N0 checking for the definition scope projection.

use super::{
    scope::{Expression, ExpressionChecker, ExpressionKind, Scope, Type},
    shape::Diagnostic,
};
use crate::n0::{check, schema, syntax};

/// Parses and type-checks an expression against the currently visible results.
pub struct N0Checker {
    pub limits: syntax::Limits,
}

fn convert(value: &Type) -> Option<schema::Type> {
    Some(match value {
        Type::Boolean => schema::Type::Bool,
        Type::Integer => schema::Type::Int,
        Type::Number => schema::Type::Number,
        Type::String => schema::Type::Str,
        Type::Null => schema::Type::None,
        Type::Array(inner) => schema::Type::List(Box::new(convert(inner)?)),
        Type::N0(value) => value.clone(),
        Type::Object | Type::Unsupported => return None,
    })
}

impl N0Checker {
    /// Returns the inferred type for values; callers must compare it with the destination schema.
    pub fn check_typed(
        &self,
        expression: &Expression<'_>,
        visible: &Scope,
    ) -> Result<Option<schema::Type>, Diagnostic> {
        let result = (|| {
            let ast = syntax::parse(expression.text, &self.limits)?;
            let mut names = std::collections::BTreeMap::new();
            for (name, value) in visible {
                let Some(value) = convert(value) else {
                    return Err(crate::n0::diagnostics::Diagnostic::new(
                        crate::n0::diagnostics::Code::Schema,
                        format!("visible value {name:?} has no complete N0 type"),
                        crate::n0::diagnostics::Span::new(0, 0),
                    ));
                };
                names.insert(name.clone(), value);
            }
            let scope = check::Scope::new(names)?;
            match expression.kind {
                ExpressionKind::Condition => check::check_condition(&ast, &scope).map(|_| None),
                ExpressionKind::Value => check::check(&ast, &scope).map(Some),
            }
        })();
        result.map_err(|error| Diagnostic {
            code: error.code.as_str(),
            path: expression.path.into(),
            step_id: (!expression.step_id.is_empty()).then(|| expression.step_id.into()),
            message: format!(
                "{} (expression bytes {}..{})",
                error.message, error.span.start, error.span.end
            ),
        })
    }
}

impl ExpressionChecker for N0Checker {
    fn check(&self, expression: &Expression<'_>, visible: &Scope) -> Vec<Diagnostic> {
        self.check_typed(expression, visible)
            .err()
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definitions::{
        self,
        scope::{self, Operation},
    };

    #[test]
    fn workflow_document_condition_uses_declared_field_types() {
        let document = br#"{"lang":1,"kind":"workflow","id":"receipt","steps":[{"id":"match","find_tasks":{"where":"task.category == 5"}}]}"#;
        let (document, _) = definitions::parse(document).unwrap();
        let step = &document["steps"][0];
        let condition = step["find_tasks"]["where"].as_str().unwrap();
        let schema = serde_json::json!({"type":"object", "properties":{"category":{"type":"string"}}, "required":["category"]});
        let task = schema::from_schema(&schema).unwrap();
        let mut visible = Scope::new();
        visible.insert("task".into(), Type::N0(task));
        let operation = Operation::Expression(Expression {
            text: condition,
            path: "/steps/0/find_tasks/where",
            step_id: step["id"].as_str().unwrap(),
            kind: ExpressionKind::Condition,
        });
        let (_, errors) = scope::check(
            &[operation],
            &visible,
            &N0Checker {
                limits: syntax::Limits::default(),
            },
        );
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, "n0.type");
        assert_eq!(errors[0].path, "/steps/0/find_tasks/where");
        assert_eq!(errors[0].step_id.as_deref(), Some("match"));
        assert!(errors[0].message.contains("expression bytes"));
    }

    #[test]
    fn conditions_values_and_optional_guards_keep_types_and_locations() {
        let checker = N0Checker {
            limits: syntax::Limits::default(),
        };
        let task = schema::from_schema(
            &serde_json::json!({"type":"object","properties":{"category":{"type":"string"}}}),
        )
        .unwrap();
        let mut visible = Scope::new();
        visible.insert("task".into(), Type::N0(task));
        let expression = |text, kind| Expression {
            text,
            kind,
            path: "/steps/0/find_tasks/where",
            step_id: "match",
        };
        let unguarded = checker
            .check_typed(
                &expression("task.category == 'invoice'", ExpressionKind::Condition),
                &visible,
            )
            .unwrap_err();
        assert_eq!(unguarded.code, "n0.unguarded_optional");
        assert_eq!(unguarded.path, "/steps/0/find_tasks/where");
        assert_eq!(
            checker.check_typed(
                &expression(
                    "task.category is not None and task.category == 'invoice'",
                    ExpressionKind::Condition
                ),
                &visible
            ),
            Ok(None)
        );
        assert_eq!(
            checker.check_typed(&expression("42", ExpressionKind::Value), &visible),
            Ok(Some(schema::Type::Int))
        );
        assert_eq!(
            checker
                .check_typed(&expression("42", ExpressionKind::Condition), &visible)
                .unwrap_err()
                .code,
            "n0.type"
        );
        let syntax = checker
            .check_typed(&expression("task.", ExpressionKind::Value), &visible)
            .unwrap_err();
        assert_eq!(syntax.code, "n0.syntax");
        assert!(syntax.message.contains("expression bytes"));
    }

    #[test]
    fn unsupported_visible_types_and_reserved_names_fail_closed() {
        let checker = N0Checker {
            limits: syntax::Limits::default(),
        };
        let expression = Expression {
            text: "True",
            path: "/where",
            step_id: "",
            kind: ExpressionKind::Condition,
        };
        let mut visible = Scope::new();
        visible.insert("x".into(), Type::Object);
        let error = checker.check_typed(&expression, &visible).unwrap_err();
        assert_eq!(error.code, "n0.schema");
        assert_eq!(error.step_id, None);
        visible.clear();
        visible.insert("now".into(), Type::String);
        assert_eq!(
            checker.check_typed(&expression, &visible).unwrap_err().code,
            "n0.reserved_name"
        );
    }
}
