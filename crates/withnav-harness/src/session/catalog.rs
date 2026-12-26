//! Listing and deleting conversations behind the session service: the
//! stored conversations of a workspace joined with the registry's
//! liveness, and the full removal of one (live teardown, memory, store).

use super::service::{Lifecycle, Service, SessionId, SessionSummary};
use crate::error::ServerError;

/// One conversation of a workspace: the stored summary plus whether a live,
/// active session with this id exists in this process.
#[derive(Debug, Clone)]
pub struct SessionListing {
    pub read_only: bool,
    pub resume_disabled_reason: Option<String>,
    pub id: SessionId,
    pub title: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Number of captain messages (`message.received` events).
    pub message_count: u64,
    /// The primary agent the session runs as.
    pub agent: String,
    pub live: bool,
    pub parent_session_id: Option<String>,
    pub child_status: Option<String>,
    pub promptable: bool,
    /// The `GET /v1/sessions/:id` summary of this row, built from the same read.
    pub summary: SessionSummary,
}

impl Service {
    /// The workspace's stored conversations, newest `updated_at` first, from
    /// one store read: each row's summary overlays its live handle on the
    /// listed metadata. A row whose saved selection cannot be read is left
    /// out so it does not hide the other conversations.
    pub async fn list(&self, workspace: &str) -> Result<Vec<SessionListing>, ServerError> {
        let rows = self
            .history()
            .list(workspace)
            .await
            .map_err(ServerError::History)?;
        let mut listings = Vec::new();
        for row in rows {
            let link = row.child_link;
            if link.is_none()
                && self
                    .unpublished_children
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&row.meta.id)
            {
                continue;
            }
            let summary = match self
                .summary_of(row.meta.id, Some((row.meta.clone(), link.clone())))
                .await
            {
                Ok(summary) => summary,
                Err(error) => {
                    tracing::warn!(session_id = %row.meta.id, %error, "session list: unreadable session skipped");
                    continue;
                }
            };
            listings.push(SessionListing {
                summary,
                read_only: row.meta.resume_disabled_reason.is_some(),
                live: matches!(
                    self.handle(row.meta.id),
                    Some(handle) if handle.lifecycle == Lifecycle::Active
                ),
                parent_session_id: link.as_ref().map(|child| child.parent_id.to_string()),
                child_status: link.as_ref().map(|child| child.status.clone()),
                promptable: link.is_none() && row.meta.resume_disabled_reason.is_none(),
                resume_disabled_reason: row.meta.resume_disabled_reason,
                id: row.meta.id,
                title: row.meta.title,
                created_at: row.meta.created_at,
                updated_at: row.meta.updated_at,
                message_count: row.message_count,
                agent: row
                    .meta
                    .primary_agent
                    .unwrap_or_else(|| crate::agent::definitions::BUILD.to_string()),
            });
        }
        Ok(listings)
    }

    /// Stops the session if live, removes it from memory and from the
    /// store. [`ServerError::SessionNotFound`] only when the id is neither
    /// in memory nor on disk.
    pub async fn delete(&self, id: SessionId) -> Result<(), ServerError> {
        let _gate = self.lifecycle_gate(id).await?;
        self.wait_child_operation(id).await;
        // A live session is closed; a stored one is a no-op; an id the store
        // does not know is a 404.
        let parent = self.handle(id).and_then(|handle| handle.parent_session_id);
        self.close_session_gated(id).await?;
        // The children are read after the close: a closed conversation admits
        // no child, so a creation that was in flight has finished and left its
        // link in the store. They are read before anything is deleted, because
        // deleting this session removes its `child_links` rows and after that
        // the list can no longer be rebuilt. The same list drives the decision
        // cleanup.
        let children = self
            .history()
            .child_ids(id)
            .await
            .map_err(ServerError::History)?;
        if parent.is_none() {
            // The root owned the conversation's "as long as this conversation
            // runs" secrets; a close ends them, and so must a delete, or they
            // linger with no conversation left to end them (a workspace one
            // stays visible to the workspace's other conversations).
            self.secrets.end_session(id);
        }
        if let Some(parent) = parent {
            self.finish_child(
                parent,
                id,
                "stopped",
                Some("deleted_by_owner".into()),
                String::new(),
            )
            .await?;
        }
        self.discard(id);
        for child in &children {
            self.discard(*child);
            self.history()
                .delete(*child)
                .await
                .map_err(ServerError::History)?;
        }
        self.history()
            .delete(id)
            .await
            .map_err(ServerError::History)?;
        self.forget_decisions(id, &children).await;
        Ok(())
    }

    /// Removes the deleted conversation's permission decisions from
    /// `withnav.db`, and those of the children deleted with it.
    ///
    /// The decision rows are not a ledger that outlives its conversation (owner
    /// decision of 2026-11-10): they hold the truncated call arguments the
    /// Captain promotes into rules, and nothing else ever deletes them, so a
    /// deleted conversation would keep them for the life of the installation.
    /// The rows are keyed by session id, one per conversation of the tree,
    /// which is why the children are passed in rather than skipped the way
    /// session-lifetime secrets are.
    ///
    /// A permission database that cannot be opened leaves the delete
    /// successful: the conversation is already gone from history, and a
    /// session whose database is unavailable already runs degraded
    /// (`permissions_unavailable`) rather than failing, so a failure here is
    /// reported and dropped. The open and the delete run on the blocking
    /// pool, as the per-session open does: the database may wait on another
    /// connection's write for its busy timeout.
    async fn forget_decisions(&self, id: SessionId, children: &[SessionId]) {
        let data_dir = self.config.data_dir.clone();
        let ids = std::iter::once(id)
            .chain(children.iter().copied())
            .map(|id| id.to_string())
            .collect::<Vec<_>>();
        let removed = tokio::task::spawn_blocking(move || {
            let store = crate::permission::store::PermissionStore::open(&data_dir)?;
            let mut removed = 0;
            for id in &ids {
                removed += store.forget_session(id)?;
            }
            Ok::<usize, crate::permission::store::Error>(removed)
        })
        .await;
        match removed {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::warn!(%error, "permission decisions not forgotten with the conversation")
            }
            Err(error) => {
                tracing::warn!(%error, "permission decisions not forgotten with the conversation")
            }
        }
    }
}
