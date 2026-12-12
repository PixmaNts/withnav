//! `GET /api/v1/mail/intake` (Owner): the inbound mail intake's health and counts. No message's
//! id, sender, subject or body, no path or account: only what the owner needs to see that the
//! folder is read, and what waits for the filter.

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::{HostState, problem};

fn instant(ms: Option<i64>) -> Option<String> {
    let ms = ms?;
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// `{"configured": false}`, or `{"configured": true, "source", "health", "last_poll_at",
/// "last_success_at", "last_error", "consecutive_failures", "cursor_set", "filter",
/// "counts": {"awaiting_filter", "passed", "set_aside", "conflicts"}}`.
pub(super) async fn status(State(state): State<HostState>) -> Response {
    let Some(info) = state.mail_intake.clone() else {
        return Json(json!({"configured": false})).into_response();
    };
    let engine = state.engine.clone();
    let source_id = info.source_id.clone();
    let counts = tokio::task::spawn_blocking(move || engine.mail_intake_counts(&source_id)).await;
    let counts = match counts {
        Ok(Ok(counts)) => counts,
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the mail intake failed");
            return problem::internal();
        }
        Err(_) => return problem::internal(),
    };
    let Some(counts) = counts else {
        return Json(
            json!({"configured": true, "source": info.kind, "health": "not_polled_yet",
            "filter": "not_configured"}),
        )
        .into_response();
    };
    Json(json!({
        "configured": true,
        "source": info.kind,
        "health": counts.health,
        "last_poll_at": instant(counts.last_poll_ms),
        "last_success_at": instant(counts.last_success_ms),
        "last_error": counts.last_error,
        "consecutive_failures": counts.failures,
        "cursor_set": counts.cursor_set,
        "filter": "not_configured",
        "counts": {
            "awaiting_filter": counts.awaiting_filter,
            "passed": counts.passed,
            "set_aside": counts.set_aside,
            "conflicts": counts.conflicts,
        }
    }))
    .into_response()
}
