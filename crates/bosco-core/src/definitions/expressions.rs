//! N0 checking of a definition's expressions against what is visible where they stand.

use super::scope::{Expression, ExpressionKind, Refusal, Scope};
use super::shape::Diagnostic;
use crate::n0::{check, schema, syntax};

/// Parses and type-checks an expression against the currently visible results.
pub struct N0Checker {
    pub limits: syntax::Limits,
}

impl N0Checker {
    /// The type an expression gives, or the refusal. A value that may be `None` comes back as
    /// `schema::Type::Optional`; a condition comes back as `None`.
    pub fn check_typed(
        &self,
        expression: &Expression<'_>,
        visible: &Scope,
    ) -> Result<Option<schema::Type>, Refusal> {
        let result = (|| {
            let ast = syntax::parse(expression.text, &self.limits)?;
            let scope = check::Scope::new(visible.clone())?;
            match expression.kind {
                ExpressionKind::Condition => check::check_condition(&ast, &scope).map(|_| None),
                ExpressionKind::Value => check::check(&ast, &scope).map(Some),
            }
        })();
        result.map_err(|error| at(error, expression))
    }
}

/// The expression checker's refusal, at the document location of the expression it refused.
fn at(error: crate::n0::diagnostics::Diagnostic, expression: &Expression<'_>) -> Diagnostic {
    Diagnostic {
        code: error.code.as_str(),
        path: expression.path.into(),
        step_id: (!expression.step_id.is_empty()).then(|| expression.step_id.into()),
        message: format!(
            "{} (expression bytes {}..{})",
            error.message, error.span.start, error.span.end
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definitions::scope::{Expression, ExpressionKind, Scope};
    use crate::n0::{schema, syntax};

    use crate::definitions;

    #[test]
    fn workflow_document_condition_uses_declared_field_types() {
        let document = br#"{"lang":1,"kind":"workflow","id":"receipt","steps":[{"id":"match","find_tasks":{"where":"task.category == 5"}}]}"#;
        let (document, _) = definitions::parse(document).unwrap();
        let step = &document["steps"][0];
        let condition = step["find_tasks"]["where"].as_str().unwrap();
        let schema = serde_json::json!({"type":"object", "properties":{"category":{"type":"string"}}, "required":["category"]});
        let task = schema::from_schema(&schema).unwrap();
        let mut visible = Scope::new();
        visible.insert("task".into(), task);
        let expression = Expression {
            text: condition,
            path: "/steps/0/find_tasks/where",
            step_id: step["id"].as_str().unwrap(),
            kind: ExpressionKind::Condition,
        };
        let error = N0Checker {
            limits: syntax::Limits::default(),
        }
        .check_typed(&expression, &visible)
        .unwrap_err();
        assert_eq!(error.code, "n0.type");
        assert_eq!(error.path, "/steps/0/find_tasks/where");
        assert_eq!(error.step_id.as_deref(), Some("match"));
        assert!(error.message.contains("expression bytes"));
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
        visible.insert("task".into(), task);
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
    fn a_reserved_visible_name_fails_closed() {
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
        visible.insert("now".into(), schema::Type::Str);
        assert_eq!(
            checker.check_typed(&expression, &visible).unwrap_err().code,
            "n0.reserved_name"
        );
    }
}
