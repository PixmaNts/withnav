//! `GET /api/v1/mail/intake` (Owner): the inbound mail intake's health and counts. No message's
//! id, sender, subject or body, no path or account: only what the owner needs to see that the
//! folder is read, and what waits for the filter.

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use serde::Deserialize;

use super::{HostState, problem};

fn filter(info: &crate::mail_intake::IntakeInfo) -> &'static str {
    if info.filter {
        "configured"
    } else {
        "not_configured"
    }
}

fn item(item: assistant_engine::Quarantined) -> serde_json::Value {
    json!({
        "ref": item.review_ref,
        "received_at": instant(Some(item.received_at_ms)),
        "quarantined_at": instant(Some(item.screened_at_ms)),
        "reason": item.reason,
        "dismissed_at": instant(item.dismissed_at_ms),
    })
}

/// `?state=open` (the default) or `all`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StateQuery {
    #[serde(default)]
    state: Option<String>,
}

/// `GET /api/v1/mail/quarantine[?state=open|all]` (Owner): the messages the filter set aside,
/// newest first, at most 200: `{"items": [{"ref", "received_at", "quarantined_at", "reason",
/// "dismissed_at"?}]}`. No message content, sender, subject or id; empty without an intake.
pub(super) async fn quarantine(
    State(state): State<HostState>,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    let open = match query.state.as_deref().unwrap_or("open") {
        "open" => true,
        "all" => false,
        _ => return problem::malformed(),
    };
    let Some(info) = state.mail_intake.clone() else {
        return Json(json!({"items": []})).into_response();
    };
    let engine = state.engine.clone();
    let read =
        tokio::task::spawn_blocking(move || engine.mail_quarantine(&info.source_id, open)).await;
    match read {
        Ok(Ok(items)) => {
            Json(json!({"items": items.into_iter().map(item).collect::<Vec<_>>()})).into_response()
        }
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the mail quarantine failed");
            problem::internal()
        }
        Err(_) => problem::internal(),
    }
}

/// `POST /api/v1/mail/quarantine/{ref}/dismiss` (Owner), empty body: the owner dismissed it; it
/// leaves the open list, nothing else happens (it is never released to a workflow). `200` with
/// the item, the same again; `404`.
pub(super) async fn dismiss(
    State(state): State<HostState>,
    reference: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(reference)) = reference else {
        return problem::not_found();
    };
    if let Err(refused) = super::conversations::empty_body(body) {
        return *refused;
    }
    let Some(info) = state.mail_intake.clone() else {
        return problem::not_found();
    };
    match state.engine.mail_dismiss(&info.source_id, &reference).await {
        Ok(Some(dismissed)) => (StatusCode::OK, Json(item(dismissed))).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "dismissing a quarantined mail failed");
            problem::internal()
        }
    }
}

fn instant(ms: Option<i64>) -> Option<String> {
    let ms = ms?;
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// `{"configured": false}`, or `{"configured": true, "source", "health", "last_poll_at",
/// "last_success_at", "last_error", "consecutive_failures", "cursor_set", "filter",
/// "counts": {"awaiting_filter", "passed", "set_aside", "dismissed", "conflicts"}}`.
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
            "filter": filter(&info)}),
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
        "filter": filter(&info),
        "extractor": if info.extractor { "configured" } else { "not_configured" },
        "counts": {
            "awaiting_filter": counts.awaiting_filter,
            "passed": counts.passed,
            "set_aside": counts.set_aside,
            "dismissed": counts.dismissed,
            "invoices": counts.invoices,
            "receipts": counts.receipts,
            "not_invoices": counts.not_invoices,
            "conflicts": counts.conflicts,
        }
    }))
    .into_response()
}
