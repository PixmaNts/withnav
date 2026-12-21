//! A workspace's conversations as the list body.

use withnav_client_api::protocol::{SessionListBody, SessionListEntry};
use withnav_harness::error::ServerError;
use withnav_harness::session::Service;

/// The workspace's conversations, newest `updated_at` first, children included.
pub async fn list_sessions(
    service: &Service,
    workspace: &str,
) -> Result<SessionListBody, ServerError> {
    let rows = service.list(workspace).await?;
    let mut sessions = Vec::with_capacity(rows.len());
    for row in rows {
        let summary = row.summary;
        sessions.push(SessionListEntry {
            yolo: summary.yolo,
            permissions_unavailable: summary.permissions_unavailable,
            bypass: summary.bypass,
            bypass_seq: summary.bypass_seq,
            incarnation: summary.incarnation,
            editor: summary.editor,
            read_only: row.read_only,
            resume_disabled_reason: row.resume_disabled_reason,
            id: row.id.to_string(),
            title: row.title,
            created_at: row.created_at,
            updated_at: row.updated_at,
            message_count: row.message_count,
            agent: summary.agent,
            model: summary.model,
            variant: summary.variant,
            source: summary.source,
            variant_source: summary.variant_source,
            gateway: summary.gateway,
            upstream_id: summary.upstream_id,
            current_seq: summary.current_seq,
            live: row.live,
            parent_session_id: row.parent_session_id,
            child_status: row.child_status,
            promptable: row.promptable,
        });
    }
    Ok(SessionListBody { sessions })
}
