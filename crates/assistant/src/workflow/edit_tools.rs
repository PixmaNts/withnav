//! Draft-only tool surface for a host that delegates workflow authoring to the Coordinator.

use std::{future::Future, path::PathBuf, pin::Pin};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::{
    error::ToolError,
    tools::{Tool, ToolContext, ToolResult},
};

use super::{Clock, SystemClock, edit};
use crate::domain::{DomainStore, Error};

/// Grant the given registry the ability to propose a draft for one host-selected workflow.
/// Do not register in sessions reading untrusted external observations. The tool cannot choose
/// a database or a workflow, and does not have an activation, approval or revert operation.
pub fn draft_tool(db: PathBuf, workflow_id: String) -> Box<dyn Tool> {
    Box::new(DraftTool { db, workflow_id })
}

struct DraftTool {
    db: PathBuf,
    workflow_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    request: String,
    toml: String,
}

fn denied(message: impl Into<String>) -> ToolError {
    ToolError::Denied {
        code: "workflow_draft_refused".to_owned(),
        message: message.into(),
    }
}

impl Tool for DraftTool {
    fn name(&self) -> &str {
        "draft_invoice_workflow"
    }

    fn schema(&self) -> Value {
        json!({"description":"Draft a reminder timing change for the invoice workflow selected by the host. The owner must review and activate separately. Required TOML keys: runtime = 'invoice-tracking', schema = 1, remind_before_ms (0–5184000000), steps = ['extract','create_item','attach_evidence','schedule_reminder','wait_paid']. Other keys, steps or effects are unsupported.",
            "type":"object", "properties":{"request":{"type":"string", "maxLength":1024},"toml":{"type":"string", "maxLength":4096}},
            "required":["request","toml"],"additionalProperties":false})
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        let db = self.db.clone();
        let workflow_id = self.workflow_id.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(ToolError::Canceled);
            }
            let args: Draft = serde_json::from_value(args)
                .map_err(|_| denied("expected exactly request and toml strings"))?;
            tokio::task::spawn_blocking(move || {
                let mut store = DomainStore::open(&db).map_err(|_| denied("draft store unavailable"))?;
                if cancel.is_cancelled() { return Err(ToolError::Canceled); }
                let edit = edit::draft_toml(&mut store, &workflow_id, &args.request, &args.toml, SystemClock.now())
                    .map_err(|err| match err {
                        Error::Invalid(msg) | Error::Stale(msg) => denied(msg),
                        Error::NotFound { .. } => denied("workflow not found"),
                        _ => denied("draft store unavailable"),
                    })?;
                Ok(ToolResult::ok(json!({"edit_id":edit.view()["id"],"state":"draft_pending_owner_review","effects_activated":false}).to_string()))
            }).await.map_err(|_| denied("draft worker unavailable"))?
        })
    }
}
