//! What a route reads from a request before it does its work.

use axum::http::{HeaderMap, StatusCode, header};

use super::problem::{self, Refusal};

/// The revision `If-Match` names, or the refusal: `428` without it, `400` unreadable.
pub(super) fn if_match(headers: &HeaderMap) -> Result<u64, Refusal> {
    let Some(expected) = headers.get(header::IF_MATCH) else {
        return Err(problem::problem(
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
            vec![],
        )
        .into());
    };
    expected
        .to_str()
        .ok()
        .and_then(|tag| tag.strip_prefix('"')?.strip_suffix('"'))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u64>().ok())
        .ok_or_else(|| problem::malformed().into())
}

/// A SHA-256 as the host writes it: 64 lowercase hex digits.
pub(super) fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
