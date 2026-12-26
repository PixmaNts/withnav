//! Delivery of a flow's `remark` action: calls the metacognition, notifies
//! the editor and writes the completed trigger record. Flow `wake` and
//! `inject_note` actions are posted by the flow effects (`flows.rs`).

use std::path::PathBuf;
use std::sync::Arc;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::navigator::TriggerKind;
use crate::navigator::document::reanchor_line;
use crate::navigator::log::{DeliveryOutcome, LogRecord, PendingTrigger, excerpt};
use crate::navigator::lsp::protocol::{RemarkNotification, RemarkParams};
use crate::navigator::metacognition::{HELP_TOOL_ROUNDS, REMARK_TOOL_ROUNDS, RemarkContext};
use crate::navigator::ports::ModelError;

use super::Runtime;
use super::trigger::TriggerContext;

impl Runtime {
    /// Delivers a `remark` branch: calls the metacognition with the rendered
    /// branch prompt and writes the completed trigger record.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn deliver_remark(
        self: &Arc<Self>,
        uri: String,
        ctx: TriggerContext,
        pending: PendingTrigger,
        prompt: String,
        instinct_cancel: CancellationToken,
        workspace_root: std::path::PathBuf,
        pinned_generation: u64,
        target: Option<crate::navigator::ConversationTarget>,
        feed: Option<crate::navigator::ConversationFeed>,
        workspace_buffers: std::collections::BTreeMap<PathBuf, String>,
    ) {
        // The instinct stage is over. Typing during it cancelled it (its
        // answer was about text that is gone); from here typing no longer
        // cancels: the remark request runs on its own handle, which only a
        // newer remark for the document or a close cancels.
        let Some(cancel) = self
            .begin_remark(
                &uri,
                &instinct_cancel,
                &ctx.help_calls,
                ctx.event == TriggerKind::Conversation.as_str(),
                pinned_generation,
                target.as_ref(),
                feed.as_ref(),
            )
            .await
        else {
            pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
            return;
        };
        if self.connection_cancel.is_cancelled()
            || cancel.is_cancelled()
            || instinct_cancel.is_cancelled()
            || self.routing_generation() != pinned_generation
            || target.as_ref().is_some_and(|target| {
                !feed.as_ref().is_some_and(|feed| {
                    feed.is_incarnation_available(target.session_id, target.incarnation)
                })
            })
        {
            self.end_remark(&uri, &cancel).await;
            pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
            return;
        }
        let remark_ctx = RemarkContext {
            uri: ctx.uri.clone(),
            language_id: ctx.language_id.clone(),
            diff: ctx.diff.clone(),
            text_excerpt: ctx.context_text.clone(),
            diagnostics: Vec::new(),
            intent: if ctx.intent_text.is_empty() {
                None
            } else {
                Some(ctx.intent_text.clone())
            },
            prompt: Some(prompt),
            workspace: Some(workspace_root.clone()),
            extra_roots: self.extra_roots(&workspace_root).await,
            open_buffers: workspace_buffers,
            tool_rounds: if ctx.called_for_help {
                HELP_TOOL_ROUNDS
            } else {
                REMARK_TOOL_ROUNDS
            },
        };
        let started = Instant::now();
        let result = tokio::select! {
            biased;
            _ = self.connection_cancel.cancelled() => None,
            _ = cancel.cancelled() => None, // superseded, or the document closed
            r = self.metacognition.remark_with_usage(&remark_ctx, &cancel) => Some(r),
        };
        self.end_remark(&uri, &cancel).await;

        let Some(crate::navigator::ports::RemarkCall { result, usage }) = result else {
            // Cancelled: a newer remark took over, or the document closed.
            pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
            return;
        };

        let valid = || {
            !self.connection_cancel.is_cancelled()
                && !cancel.is_cancelled()
                && !instinct_cancel.is_cancelled()
                && self.routing_generation() == pinned_generation
                && target.as_ref().is_none_or(|target| {
                    feed.as_ref().is_some_and(|feed| {
                        feed.is_incarnation_available(target.session_id, target.incarnation)
                    })
                })
        };
        if !valid() || !self.has_root(&workspace_root).await || !valid() {
            pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
            return;
        }

        let model = self
            .metacognition_model
            .clone()
            .unwrap_or_else(|| "metacognition".to_string());
        match result {
            Ok(Some(remark)) => {
                // Typing while the remark was being written does not kill
                // it: it is delivered when its line survived the edits, at
                // the line's place in the current text. A line that was
                // changed or removed has nothing left to talk about.
                let line = {
                    let mut state = self.documents.lock().await;
                    if !valid() {
                        pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
                        return;
                    }
                    let anchored = state.get_mut(&uri).and_then(|doc| {
                        let line = if doc.version == ctx.version {
                            Some(remark.line)
                        } else {
                            reanchor_line(&ctx.text, &doc.text, remark.line)
                        }?;
                        doc.last_remark = Some(Instant::now());
                        doc.help.answer(&ctx.help_calls);
                        // A conversation remark considered no diff.
                        if ctx.event != TriggerKind::Conversation.as_str() {
                            doc.rebase_to(&ctx.text);
                        }
                        Some(line)
                    });
                    let Some(line) = anchored else {
                        tracing::info!(uri = %ctx.uri, "dropping remark whose line is gone");
                        pending.finish(
                            &self.log,
                            DeliveryOutcome::Cancelled {
                                reason: Some("stale_version"),
                            },
                        );
                        return;
                    };
                    line
                };
                if !valid() {
                    pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
                    return;
                }
                let id = crate::navigator::new_ulid_string();
                let latency = started.elapsed().as_millis();
                self.log.append(&LogRecord::Call {
                    layer: "metacognition",
                    model: &model,
                    latency_ms: latency,
                    input_tokens: usage.map(|u| u.prompt_tokens),
                    output_tokens: usage.map(|u| u.completion_tokens),
                    cancelled: false,
                    purpose: None,
                });
                self.log.append(&LogRecord::Remark {
                    id: &id,
                    uri: &ctx.uri,
                    line,
                    text: &remark.text,
                    model: &model,
                    latency_ms: latency,
                });
                if !valid() {
                    pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
                    return;
                }
                self.client
                    .send_notification::<RemarkNotification>(RemarkParams {
                        id: id.clone(),
                        uri: uri.clone(),
                        line,
                        text: remark.text,
                    })
                    .await;
                pending.finish(&self.log, DeliveryOutcome::Remark { remark_id: id });
                self.set_status("idle", None).await;
            }
            Ok(None) => {
                let mut state = self.documents.lock().await;
                if !valid() {
                    pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
                    return;
                }
                if let Some(doc) = state.get_mut(&uri) {
                    if ctx.event != TriggerKind::Conversation.as_str() {
                        doc.rebase_to(&ctx.text);
                    }
                    doc.help.answer(&ctx.help_calls);
                }
                drop(state);
                if !valid() {
                    pending.finish(&self.log, DeliveryOutcome::Cancelled { reason: None });
                    return;
                }
                self.log.append(&LogRecord::Call {
                    layer: "metacognition",
                    model: &model,
                    latency_ms: started.elapsed().as_millis(),
                    input_tokens: usage.map(|u| u.prompt_tokens),
                    output_tokens: usage.map(|u| u.completion_tokens),
                    cancelled: false,
                    purpose: None,
                });
                self.log.append(&LogRecord::Silent {
                    uri: &ctx.uri,
                    model: &model,
                    latency_ms: started.elapsed().as_millis(),
                });
                pending.finish(&self.log, DeliveryOutcome::Silent { reason: None });
                self.set_status("idle", None).await;
            }
            Err(ModelError::OverBudget { .. }) => {
                // Nothing was judged: the document is not rebased and a call
                // for help stays open, so the next trigger sees the same
                // change. Recording silence here consumed unjudged edits.
                self.log.append(&LogRecord::Call {
                    layer: "metacognition",
                    model: &model,
                    latency_ms: started.elapsed().as_millis(),
                    input_tokens: usage.map(|u| u.prompt_tokens),
                    output_tokens: usage.map(|u| u.completion_tokens),
                    cancelled: true,
                    purpose: None,
                });
                pending.finish(
                    &self.log,
                    DeliveryOutcome::None {
                        reason: "over_budget",
                    },
                );
                self.set_status("idle", None).await;
            }
            Err(error) => {
                self.log.append(&LogRecord::Call {
                    layer: "metacognition",
                    model: &model,
                    latency_ms: started.elapsed().as_millis(),
                    input_tokens: usage.map(|u| u.prompt_tokens),
                    output_tokens: usage.map(|u| u.completion_tokens),
                    cancelled: false,
                    purpose: None,
                });
                // A malformed answer is a model failure, not a provider
                // failure: different delivered outcome in the log.
                if let ModelError::Malformed(raw) = &error {
                    self.log.append(&LogRecord::Malformed {
                        uri: &ctx.uri,
                        model: &model,
                        latency_ms: started.elapsed().as_millis(),
                        raw_excerpt: &excerpt(raw, 400),
                    });
                    pending.finish(&self.log, DeliveryOutcome::Malformed);
                    self.set_status(
                        "error",
                        Some("model answer violated the prompt contract".to_string()),
                    )
                    .await;
                } else {
                    let message = error.to_string();
                    self.log.append(&LogRecord::Error {
                        uri: &ctx.uri,
                        message: &message,
                    });
                    pending.finish(&self.log, DeliveryOutcome::ProviderError { reason: None });
                    self.set_status("error", Some(message)).await;
                }
            }
        }
    }
}
