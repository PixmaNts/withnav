//! Authentication for the assistant HTTP API.
//!
//! The listener requires a pre-provisioned bearer token. It is supplied to the server by
//! environment, not by a command-line argument or URL.

use axum::http::{HeaderMap, header};
use subtle::ConstantTimeEq;

pub(crate) const SESSION_COOKIE: &str = "assistant_session";

pub(crate) fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find_map(|(name, value)| (name == SESSION_COOKIE && !value.is_empty()).then_some(value))
}

pub(crate) fn origin_allowed(headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return true;
    };
    origins.next().is_none()
        && headers.get(header::HOST).is_some_and(|host| {
            origin
                .to_str()
                .ok()
                .zip(host.to_str().ok())
                .is_some_and(|(origin, host)| {
                    !host.is_empty()
                        && ["http://", "https://"]
                            .iter()
                            .any(|scheme| origin.strip_prefix(scheme) == Some(host))
                })
        })
}

/// Refuse short or malformed tokens before starting a listener.
pub fn validate_token(token: &str) -> Result<(), &'static str> {
    if token.len() < 32 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("ASSISTANT_TOKEN must contain at least 32 visible ASCII characters");
    }
    Ok(())
}

/// A token comparison that does not short-circuit on the first differing byte.
pub fn authorized(headers: &HeaderMap, expected: &str) -> bool {
    let Some(provided) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
    else {
        return false;
    };
    if provided.len() != expected.len() {
        return false;
    }
    bool::from(provided.as_bytes().ct_eq(expected.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn requires_a_well_formed_bearer_token() {
        let token = "12345678901234567890123456789012";
        assert!(validate_token(token).is_ok());
        assert!(validate_token("short").is_err());
        assert!(validate_token("1234567890123456789012345678901\n").is_err());
        let mut headers = HeaderMap::new();
        assert!(!authorized(&headers, token));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer 12345678901234567890123456789013"),
        );
        assert!(!authorized(&headers, token));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer 02345678901234567890123456789012"),
        );
        assert!(!authorized(&headers, token));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer incorrect"),
        );
        assert!(!authorized(&headers, token));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer 12345678901234567890123456789012"),
        );
        assert!(authorized(&headers, token));
    }
}
