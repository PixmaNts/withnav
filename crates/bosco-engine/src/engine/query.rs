//! What every list of the API reads from its query: a page's cursor and size, and the diagnostic
//! that refuses a parameter.

use bosco_core::api::web::{DEFAULT_LIMIT, Diagnostic, MAX_LIMIT};

pub(super) fn diagnostic(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_query".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

/// A cursor is the `next_cursor` of an earlier page; clients never build one.
pub(super) fn cursor(text: Option<&str>, errors: &mut Vec<Diagnostic>) -> Option<i64> {
    let text = text?;
    match text.parse::<i64>() {
        Ok(sequence) if sequence > 0 && text == sequence.to_string() => Some(sequence),
        _ => {
            errors.push(diagnostic("cursor", "not a cursor this server returned"));
            None
        }
    }
}

pub(super) fn limit(limit: Option<u32>, errors: &mut Vec<Diagnostic>) -> u32 {
    match limit {
        None => DEFAULT_LIMIT,
        Some(limit) if (1..=MAX_LIMIT).contains(&limit) => limit,
        Some(_) => {
            errors.push(diagnostic("limit", "between 1 and 200"));
            DEFAULT_LIMIT
        }
    }
}
