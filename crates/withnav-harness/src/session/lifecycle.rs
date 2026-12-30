//! Teardown and close: the ordered fence that ends a session, and `discard`.
//! The sequencer owns `session.end`; this module only orders the steps. A
//! closed session leaves the registry: its history is answered from the
//! store.

use std::time::Duration;

use super::service::{Lifecycle, Service, SessionHandle, SessionId};
use crate::error::ServerError;

/// Upper bound on each wait during teardown: the runtime task unwinding, and
/// the sequencer finishing after its fence. The actor token is already
/// cancelled at that point, so an interrupted provider stream ends promptly;
/// the cap only covers a wedged runtime or sequencer so `/stop` and shutdown
/// are bounded. On timeout the backstop fence still makes `session.end` the
/// last event.
const TEARDOWN_AWAIT_CAP: Duration = Duration::from_secs(10);

impl Service {
    /// Ownership inspection and lifecycle claim share admission; waits always retry.
    async fn claim_lifecycle_stop(&self, id: SessionId) -> Option<SessionHandle> {
        self.test_points
            .park(crate::session::test_points::ParkPoint::LifecycleClaim)
            .await;
        loop {
            let pending = {
                let _admission = self.admission_gate.lock().await;
                let pending = self
                    .child_operations
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .cloned();
                if pending.is_none() {
                    let target = self.mark_stopping(id);
                    if let Some(handle) = &target {
                        handle.session_cancel.cancel();
                    }
                    return target;
                }
                pending
            };
            if let Some(pending) = pending {
                pending.cancelled().await;
            }
        }
    }
    /// Ordered teardown of ONE session (`/stop`): `Stopping` FIRST (so
    /// concurrent requests see it), cancel the session token, wait for the
    /// runtime to unwind, fence the sequencer (`session.end` is the LAST
    /// event), wait until `session.end` is emitted, flush it to the store,
    /// THEN drop the registry entry. Idempotent: a conversation that is
    /// already closed (or only stored) is a no-op; unknown is a 404.
    pub async fn close_session(&self, id: SessionId) -> Result<(), ServerError> {
        // A kept question outlives the process and a stop withdraws it: a stopped conversation
        // that waits is resumed to take it.
        if self.host().keeps_questions && self.handle(id).is_none() {
            let waiting = self.history().waiting().await;
            let waiting = waiting.map_err(ServerError::History)?;
            if waiting.iter().any(|one| one.session == id) {
                // Boxed: inline, a resume makes every stop's future so large that a debug build
                // overflowed a 2 MiB thread stack (Windows CI, 2026-12-30).
                Box::pin(self.answering_handle(id)).await?;
            }
        }
        self.close_session_waking(id, true).await
    }

    /// [`Self::close_session`]; with `wake` false a child's parent is not woken for its end,
    /// and reads it on its next turn.
    pub(super) async fn close_session_waking(
        &self,
        id: SessionId,
        wake: bool,
    ) -> Result<(), ServerError> {
        let _gate = self.lifecycle_gate(id).await?;
        self.ensure_not_archived(id).await?;
        self.wait_child_operation(id).await;
        let parent = self.handle(id).and_then(|h| h.parent_session_id);
        self.close_session_gated(id).await?;
        if parent.is_none() {
            // Secrets given for as long as this conversation runs end with it.
            self.secrets.end_session(id);
        }
        if let Some(parent) = parent {
            let reason = Some("stopped_by_owner".into());
            if wake {
                self.finish_child(parent, id, "stopped", reason, String::new())
                    .await?;
            } else {
                self.record_child_end(parent, id, "stopped", reason, String::new())
                    .await?;
            }
        }
        Ok(())
    }

    /// [`Service::close_session`] for a caller that already holds the
    /// lifecycle gate.
    pub(super) async fn close_session_gated(&self, id: SessionId) -> Result<(), ServerError> {
        self.close_tree_gated(id, "stop requested").await
    }

    /// Closes `id` and its children with `reason` on `session.end`. The
    /// caller holds the lifecycle gate.
    async fn close_tree_gated(&self, id: SessionId, reason: &str) -> Result<(), ServerError> {
        let target = self.claim_lifecycle_stop(id).await;
        let claimed_children = {
            let _admission = self.admission_gate.lock().await;
            let children = self
                .lock_sessions()
                .iter()
                .filter(|(_, h)| h.parent_session_id == Some(id))
                .map(|(id, _)| *id)
                .collect::<Vec<_>>();
            let mut claimed = std::collections::HashMap::new();
            for child in children {
                if self
                    .child_operations
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains_key(&child)
                {
                    continue;
                }
                if let Some(handle) = self.mark_stopping(child) {
                    handle.session_cancel.cancel();
                    claimed.insert(child, handle);
                }
            }
            claimed
        };
        if let Some(handle) = target {
            self.fence_and_remove(id, handle, reason).await;
            self.close_children(id, claimed_children).await?;
            return Ok(());
        }
        let stored = self
            .history()
            .exists(id)
            .await
            .map_err(ServerError::History)?;
        if stored {
            self.close_children(id, claimed_children).await?;
            Ok(())
        } else {
            Err(ServerError::SessionNotFound(id.to_string()))
        }
    }

    async fn close_children(
        &self,
        parent: SessionId,
        mut claimed: std::collections::HashMap<SessionId, SessionHandle>,
    ) -> Result<(), ServerError> {
        for child in self
            .history()
            .child_ids(parent)
            .await
            .map_err(ServerError::History)?
        {
            let handle = match claimed.remove(&child) {
                Some(handle) => Some(handle),
                None => self.claim_lifecycle_stop(child).await,
            };
            if let Some(handle) = handle {
                self.fence_and_remove(child, handle, "parent stopped").await;
            }
            self.finish_child(
                parent,
                child,
                "stopped",
                Some("parent_stopped".into()),
                String::new(),
            )
            .await?;
        }
        Ok(())
    }

    /// Watches one incarnation of a root session for an end nobody asked
    /// for: its runtime returning (a failed delivery or checkpoint, a failed
    /// publish, a panic) or its sequencer closing on a failed store write.
    /// Such a session is closed like a stop, `session.end` naming the cause,
    /// and leaves the registry, so a message to it asks for a resume instead
    /// of failing as "stopping" for good. A stop or shutdown cancels the
    /// session first and closes it itself: the watcher then does nothing.
    pub(super) fn supervise_runtime(&self, id: SessionId, handle: &SessionHandle) {
        let service = self.clone();
        let incarnation = handle.incarnation;
        let status = handle.status.clone();
        let sequencer = handle.sequencer.clone();
        let cancel = handle.session_cancel.clone();
        tokio::spawn(async move {
            let unexplained = tokio::select! {
                _ = status.ended.cancelled() => "the runtime stopped unexpectedly",
                _ = sequencer.closed() => "the event stream closed",
                _ = cancel.cancelled() => return,
            };
            if cancel.is_cancelled() {
                return;
            }
            let cause = status.exit_cause().unwrap_or_else(|| unexplained.into());
            service
                .end_runtime(id, incarnation, &format!("runtime ended: {cause}"))
                .await;
        });
    }

    /// Closes the incarnation `incarnation` of `id` with `reason`, through
    /// the same gated path as a stop. A newer incarnation (the conversation
    /// was resumed meanwhile) or a session already stopping is left alone.
    async fn end_runtime(&self, id: SessionId, incarnation: ulid::Ulid, reason: &str) {
        let Ok(_gate) = self.lifecycle_gate(id).await else {
            return;
        };
        let current = self
            .handle(id)
            .is_some_and(|h| h.incarnation == incarnation && h.lifecycle == Lifecycle::Active);
        if !current {
            return;
        }
        tracing::warn!(session_id = %id, reason, "session runtime ended on its own; closing it");
        if let Err(error) = self.close_tree_gated(id, reason).await {
            tracing::error!(session_id = %id, %error, "closing an ended session failed");
        }
        self.secrets.end_session(id);
    }

    /// Graceful shutdown: stop every active session (each one's fence emits
    /// its `session.end`), then shut the MCP servers down and return so axum
    /// finishes draining. Sessions stop first: an agent still running during
    /// MCP cleanup could go on to its next queued tool call. The status bridge
    /// stops with the sessions: nothing is left to tell.
    pub async fn close_all(&self) {
        self.stop_all_sessions().await;
        self.mcp_bridge.shutdown().await;
        self.mcp.shutdown().await;
    }

    async fn stop_all_sessions(&self) {
        let _shutdown = self.gates.shutdown().await;
        // Refuse new work, then let the admitted messages and session starts finish: a session
        // being started is registered before its ticket drops, so the loop below ends it.
        self.try_close(true);
        while self.pending_work() > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        loop {
            let admission = self.admission_gate.lock().await;
            let owned = self
                .child_operations
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let targets: Vec<(SessionId, SessionHandle)> = {
                let mut guard = self.lock_sessions();
                guard
                    .iter_mut()
                    .filter(|(id, _)| !owned.contains_key(id))
                    .map(|(id, handle)| {
                        handle.lifecycle = Lifecycle::Stopping;
                        // A child ends with the process: its request is not kept.
                        if handle.parent_session_id.is_none() {
                            handle
                                .status
                                .shutting_down
                                .store(true, std::sync::atomic::Ordering::Release);
                        }
                        handle.session_cancel.cancel();
                        (*id, handle.clone())
                    })
                    .collect()
            };
            drop(admission);
            self.test_points
                .park(crate::session::test_points::ParkPoint::ShutdownSnapshot)
                .await;
            if targets.is_empty() && owned.is_empty() {
                let _admission = self.admission_gate.lock().await;
                if self.lock_sessions().is_empty()
                    && self
                        .child_operations
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_empty()
                {
                    break;
                }
                continue;
            }
            for operation in owned.into_values() {
                operation.cancelled().await;
            }
            for (id, handle) in targets {
                self.wait_child_operation(id).await;
                let parent = handle.parent_session_id;
                self.fence_and_remove(id, handle, "shutdown").await;
                if let Some(parent) = parent {
                    let _ = self
                        .finish_child(
                            parent,
                            id,
                            "stopped",
                            Some("shutdown".into()),
                            String::new(),
                        )
                        .await;
                }
            }
        }
    }

    /// Teardown order. The RUNTIME owns the terminal tail: the session-token
    /// cancel interrupts the actor and the runtime's natural outcome path
    /// emits `turn.end{interrupted}` then `agent.state{Idle}` before it
    /// returns. The manager (1) cancels and awaits the runtime JoinHandle
    /// (bounded; on breach the task is ABORTED because a dropped JoinHandle
    /// would only DETACH it), (2) fires the fence with `reason`, the only
    /// `session.end` of a running session (a sequencer already closed by a
    /// failed store write ignores it: never a second `session.end`), (3)
    /// waits for the sequencer to finish, so
    /// `session.end` has been emitted and queued to the store writer, (4)
    /// flushes the store, and (5) removes the registry entry. No lock is held
    /// across any await.
    pub(super) async fn fence_and_remove(
        &self,
        id: SessionId,
        handle: SessionHandle,
        reason: &str,
    ) {
        handle.session_cancel.cancel();
        handle.status.watchdog.supervisor_cancel.cancel();
        let supervisor = handle
            .status
            .root_supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(supervisor) = supervisor {
            let _ = supervisor.await;
        }
        let pending = handle
            .publications
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for publication in pending {
            publication.cancelled().await;
        }
        drop(handle.inbox_tx);

        if let Some(mut task) = handle
            .runtime_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
        {
            // Await by reference so the JoinHandle survives the timeout (a
            // dropped JoinHandle DETACHES the task instead of aborting it).
            if tokio::time::timeout(TEARDOWN_AWAIT_CAP, &mut task)
                .await
                .is_err()
            {
                // DEGRADED path: the runtime outlived the cap. Abort it and
                // REAP it (the abort lands at the task's next poll; the await
                // proves it can emit no more). Its terminal tail is lost.
                task.abort();
                let _ = task.await;
            }
        }
        let _ = handle.sequencer.close_session(reason);
        if tokio::time::timeout(TEARDOWN_AWAIT_CAP, handle.sequencer.closed())
            .await
            .is_err()
        {
            tracing::error!(session_id = %id, "sequencer did not close in time; dropping it");
        }
        self.lock_sessions().remove(&id);
    }

    /// Marks an ACTIVE session `Stopping` under the registry lock and
    /// returns its handle; `None` for anything else. The entry stays in the
    /// map until the close finishes, so a concurrent request sees `Stopping`
    /// rather than a hole.
    pub(super) fn mark_stopping(&self, id: SessionId) -> Option<SessionHandle> {
        let mut guard = self.lock_sessions();
        let handle = guard.get_mut(&id)?;
        if handle.lifecycle != Lifecycle::Active {
            return None;
        }
        handle.lifecycle = Lifecycle::Stopping;
        Some(handle.clone())
    }

    /// Removes a session from the registry: the DELETE route's memory half.
    /// Call after `close_session` (live) or on a stored-only id.
    pub fn discard(&self, id: SessionId) {
        self.lock_sessions().remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    use ulid::Ulid;

    use super::*;
    use crate::agent::actor::AgentActor;
    use crate::bus::SessionBus;
    use crate::bus::sequencer::Sequencer;
    use crate::session::actor::start_candidate;
    use crate::session::service::tests::test_service;
    use crate::tools::{Registry, ToolContext};

    /// A real, never-driven actor: the stand-in result of the detached
    /// runtime task the registry-level tests below construct handles with.
    fn idle_actor() -> AgentActor {
        use crate::provider::config::{ProviderConfig, ReasoningHistory};
        use std::collections::BTreeMap;
        AgentActor::new(
            Registry::new(),
            ToolContext {
                secrets: None,
                binding: None,
                workspace: std::env::temp_dir(),
                writable_roots: vec![std::env::temp_dir()],
                readable_roots: Vec::new(),
            },
            ProviderConfig {
                base_url: "http://127.0.0.1:1".into(),
                api_key_env: None,
                headers: BTreeMap::new(),
                connect_timeout_ms: 100,
                request_timeout_ms: 100,
                catalog_format: None,
            },
            "test-key".into(),
            "test-model".into(),
            ReasoningHistory::Preserve,
            Some(64),
            tokio_util::sync::CancellationToken::new(),
            std::sync::Arc::new(crate::provider::openai::ClientCache::new()),
        )
    }

    // ---- defect-fix proofs (virtual time: deterministic, no sleeps) ----

    /// A registry handle whose runtime task is a stand-in: parks forever
    /// (never fences) — the "wedged/foreign runtime" the cap+backstop path
    /// exists for.
    fn wedged_runtime_handle() -> SessionHandle {
        SessionHandle {
            flows: None,
            skills: Arc::default(),
            publications: Arc::default(),
            incarnation: Ulid::generate(),
            inbox_tx: mpsc::channel(1).0,
            permissions: mpsc::channel(1).0,
            sequencer: Sequencer::spawn(Ulid::generate(), SessionBus::default(), 0),
            session_cancel: CancellationToken::new(),
            runtime_task: Arc::new(Mutex::new(Some(tokio::spawn(async {
                std::future::pending::<()>().await;
                #[allow(unreachable_code)]
                idle_actor()
            })))),
            mcp_tools: Default::default(),
            lifecycle: Lifecycle::Active,
            workspace: PathBuf::from("/w"),
            selected: Arc::new(std::sync::Mutex::new(
                crate::session::service::SelectedModel {
                    provenance: None,
                    role: crate::agent::definitions::Agents::builtin()
                        .get("build")
                        .unwrap()
                        .clone(),
                    agent: "build".into(),
                    execution: None,
                    alias: "fast".to_string(),
                    resolution: None,
                    revision: 1,
                    variant: None,
                    offer: Arc::default(),
                },
            )),
            status: Arc::default(),
            parent_session_id: None,
        }
    }

    // Given a runtime wedged mid-turn (it outlives the teardown await cap)
    // When close_session runs
    // Then the wedged task is ABORTED (not detached), the manager's backstop
    //      fence fires, session.end is the last event, the sequencer is
    //      closed and the registry entry is gone
    #[tokio::test(flavor = "current_thread")]
    async fn wedged_runtime_is_aborted_and_backstop_fenced_with_exact_final_seq() {
        // Virtual time: the 10s teardown cap elapses instantly while the
        // wedged stand-in (which awaits nothing) stays parked.
        tokio::time::pause();
        let (_dir, state) = test_service();
        let id = Ulid::generate();
        let handle = wedged_runtime_handle();
        handle
            .sequencer
            .publish(start_candidate(Path::new("/w")))
            .expect("start");
        let observer = handle.sequencer.subscribe_since(None).await.unwrap();
        state.lock_sessions().insert(id, handle.clone());

        state.close_session(id).await.expect("close");

        assert_eq!(collect_session_end_seq(observer).await, 1);
        let reply = handle.sequencer.subscribe_since(None).await;
        assert!(reply.is_err(), "the backstop fence closed the sequencer");
        assert!(state.handle(id).is_none());
        assert_eq!(state.session_count(), 0);
    }

    // Given a runtime that tears down faithfully (emits its terminal tail,
    // fires the CloseSession fence from ITS teardown, then exits) — the
    // production stop ordering
    // When close_session awaits that runtime
    // Then exactly one session.end exists, after the late tail event, and
    //      the registry entry is gone
    #[tokio::test]
    async fn the_runtime_fence_yields_one_session_end_after_the_late_tail() {
        use crate::bus::event::EventKind;
        use crate::bus::sequencer::Candidate;

        let (_dir, state) = test_service();
        let id = Ulid::generate();
        let mut handle = wedged_runtime_handle();
        handle
            .sequencer
            .publish(start_candidate(Path::new("/w")))
            .expect("start");
        // The faithful runtime teardown: late tail event, THEN the fence,
        // THEN the task exits — all after the manager's cancel.
        let seq = handle.sequencer.clone();
        handle.runtime_task = Arc::new(Mutex::new(Some(tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let _ = seq.publish(Candidate::new(
                EventKind::TurnEnd,
                serde_json::json!({ "outcome": "interrupted" }),
            ));
            let _ = seq.close_session("runtime teardown");
            idle_actor()
        }))));
        state.lock_sessions().insert(id, handle.clone());

        // The TEST's own probe observes the real session.end payload.
        let observer = handle.sequencer.subscribe_since(None).await.unwrap();
        state.close_session(id).await.expect("close");

        assert_eq!(collect_session_end_seq(observer).await, 2);
        assert!(state.handle(id).is_none());
    }

    /// Spawns `close_session(a)` on a wedged runtime and returns once its
    /// teardown is under way: `a` is `Stopping` and its tree gate is held
    /// for the teardown cap (10 s) by a runtime that never exits.
    async fn wedged_teardown(state: &Service, a: SessionId) -> tokio::task::JoinHandle<()> {
        state.lock_sessions().insert(a, wedged_runtime_handle());
        let closing = state.clone();
        let task = tokio::spawn(async move {
            let _ = closing.close_session(a).await;
        });
        while state
            .handle(a)
            .is_some_and(|h| h.lifecycle == Lifecycle::Active)
        {
            tokio::task::yield_now().await;
        }
        task
    }

    // Given conversation A stuck in a degraded teardown (its runtime ignores
    // cancellation, so the stop holds A's gate for the 10 s cap)
    // When the Captain runs a slash command on, and resumes, an unrelated B
    // Then both answer at once, while A is still stopping
    #[tokio::test]
    async fn an_unrelated_tree_does_not_wait_for_a_degraded_teardown() {
        let (_dir, state) = test_service();
        let (a, b) = (Ulid::generate(), Ulid::generate());
        let b_handle = wedged_runtime_handle();
        b_handle
            .sequencer
            .publish(start_candidate(Path::new("/w")))
            .expect("start");
        state.lock_sessions().insert(b, b_handle);
        let teardown = wedged_teardown(&state, a).await;

        let started = std::time::Instant::now();
        let outcome =
            tokio::time::timeout(Duration::from_secs(2), state.run_command(b, "help", ""))
                .await
                .expect("a command on B never waits for A's teardown")
                .expect("command");
        assert!(outcome.ok);
        let (resumed, existed) = tokio::time::timeout(
            Duration::from_secs(2),
            state.create_or_resume_session(Path::new("/w"), None, false, Some(b)),
        )
        .await
        .expect("a resume of B never waits for A's teardown")
        .expect("resume");
        assert_eq!((resumed, existed), (b, true));
        assert!(started.elapsed() < TEARDOWN_AWAIT_CAP);
        assert!(
            state
                .handle(a)
                .is_some_and(|h| h.lifecycle == Lifecycle::Stopping),
            "A's teardown is still running"
        );
        teardown.abort();
    }

    // Given conversation A stuck in a degraded teardown
    // When its subagent is stopped
    // Then the subagent's stop waits for A's tree gate
    #[tokio::test]
    async fn a_subagent_waits_for_its_parent_trees_gate() {
        let (_dir, state) = test_service();
        let (a, child) = (Ulid::generate(), Ulid::generate());
        let mut child_handle = wedged_runtime_handle();
        child_handle.parent_session_id = Some(a);
        state.lock_sessions().insert(child, child_handle);
        let teardown = wedged_teardown(&state, a).await;

        assert!(
            tokio::time::timeout(Duration::from_millis(200), state.lifecycle_gate(child))
                .await
                .is_err(),
            "the child shares its root's gate"
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(200),
                state.lifecycle_gate(Ulid::generate())
            )
            .await
            .is_ok(),
            "an unrelated root does not"
        );
        teardown.abort();
    }

    /// Drains an observer probe (replay + live) until session.end lands and
    /// returns its seq.
    async fn collect_session_end_seq(mut probe: crate::bus::SubscribeReply) -> u64 {
        let mut end_seq = 0;
        if let crate::bus::ResumeOutcome::Replay(replay) = &probe.replay {
            for env in replay {
                if env.kind.as_str() == "session.end" {
                    end_seq = env.seq;
                }
            }
        }
        if let Some(mut live) = probe.live.take() {
            while let Ok(Some(env)) =
                tokio::time::timeout(std::time::Duration::from_secs(5), live.recv()).await
            {
                if env.kind.as_str() == "session.end" {
                    end_seq = env.seq;
                    break;
                }
            }
        }
        end_seq
    }
}
