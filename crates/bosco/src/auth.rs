//! The cookies of the HTTP API.

use axum::http::{HeaderMap, header};

pub(crate) const SESSION_COOKIE: &str = "bosco_session";

pub(crate) fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    cookie(headers, SESSION_COOKIE)
}

/// The value of the cookie called `name`, unless it is empty.
pub(crate) fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find_map(|(named, value)| (named == name && !value.is_empty()).then_some(value))
}
