//! What an expression may read: the names visible where it stands and their N0 types, and the
//! check an expression goes through against them.

use super::shape::Diagnostic;
use crate::n0::schema;
use std::collections::BTreeMap;

/// The names visible to an expression, with their types. `event` and a step's result appear here
/// once the step that writes them has run.
pub type Scope = BTreeMap<String, schema::Type>;

/// One expression to check, and where it stands in the document.
pub struct Expression<'a> {
    pub text: &'a str,
    pub path: &'a str,
    pub step_id: &'a str,
    pub kind: ExpressionKind,
}

/// Whether an expression must give a truth value, or any value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpressionKind {
    Condition,
    Value,
}

/// An expression the checker refused, at the document location it was written.
pub type Refusal = Diagnostic;
