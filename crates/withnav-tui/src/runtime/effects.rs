//! Runs the effects the reducer asks for. HTTP effects run in spawned tasks
//! that report back as tagged `ClientEvent`s; nothing here touches the
//! terminal, so tests drive it without one.
use std::{future::Future, sync::Arc};

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    TuiHost,
    input::Editor,
    protocol::{ClientEvent, Effect, Generation, SubmitRequest, SubmitResponse},
    reducer::strip_controls,
    state::{MAX_ATTACHMENT_BYTES, PendingAttachment, Uploaded},
};
use withnav_client::{
    client::Client,
    stream::{self, StreamEvent},
};
use withnav_client_api::{
    attachment::{ImageRef, human_size},
    command::ContentBlock,
};

/// What the loop does after an effect ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Quit,
}

/// The values an effect is tagged with when it runs.
#[derive(Debug, Clone)]
pub struct Context {
    /// The state's current generation: results of an older one are dropped
    /// by the reducer.
    pub generation: Generation,
    /// The conversation `SendAt` and `Stop` talk to, if one exists.
    pub session_id: Option<String>,
    /// `State.workspace`: the single source for model, session-list and resume requests.
    pub workspace: String,
    /// Where the user settings are saved; `None` saves nothing.
    pub config_dir: Option<std::path::PathBuf>,
}

struct ActiveStream {
    cancel: CancellationToken,
    generation: Generation,
    child_session_id: Option<String>,
}

/// Owns the client, the event channel and the live event streams, one per open tab.
pub struct Executor {
    client: Client,
    tx: mpsc::Sender<ClientEvent>,
    streams: Vec<ActiveStream>,
    request: u64,
    saves: mpsc::UnboundedSender<Box<dyn FnOnce() -> Option<ClientEvent> + Send>>,
    host: Arc<dyn TuiHost>,
    /// [`SAVE_WAIT`]; tests shorten it.
    save_wait: std::time::Duration,
}

impl Executor {
    pub fn new(client: Client, tx: mpsc::Sender<ClientEvent>, host: Arc<dyn TuiHost>) -> Self {
        let (saves, mut pending) =
            mpsc::unbounded_channel::<Box<dyn FnOnce() -> Option<ClientEvent> + Send>>();
        let events = tx.clone();
        tokio::spawn(async move {
            while let Some(save) = pending.recv().await {
                match tokio::task::spawn_blocking(save).await {
                    Ok(Some(event)) => {
                        let _ = events.send(event).await;
                    }
                    Ok(None) => {}
                    Err(error) => tracing::warn!("settings save worker failed: {error}"),
                }
            }
        });
        Self {
            client,
            tx,
            streams: Vec::new(),
            request: 0,
            saves,
            host,
            save_wait: SAVE_WAIT,
        }
    }

    /// Cancels every stream whose generation is not in `live`: a closed tab, or a tab that moved
    /// to another conversation.
    pub fn retire_streams(&mut self, live: &[Generation]) {
        self.streams.retain(|s| {
            let keep = live.contains(&s.generation);
            if !keep {
                s.cancel.cancel();
            }
            keep
        });
    }

    /// Stops the stream of `generation`, if any.
    pub fn cancel_stream(&mut self, generation: &Generation) {
        self.retire_streams_where(|g| g == generation);
    }

    /// Stops every stream.
    pub fn cancel_streams(&mut self) {
        self.retire_streams_where(|_| true);
    }

    fn retire_streams_where(&mut self, stop: impl Fn(&Generation) -> bool) {
        self.streams.retain(|s| {
            let gone = stop(&s.generation);
            if gone {
                s.cancel.cancel();
            }
            !gone
        });
    }

    /// A sender into the loop's event channel, for tests that inject events.
    pub fn sender(&self) -> mpsc::Sender<ClientEvent> {
        self.tx.clone()
    }

    #[cfg(test)]
    pub async fn flush_saves(&self) {
        self.save_barrier().unwrap().await.unwrap();
    }

    fn save_barrier(&self) -> Result<tokio::sync::oneshot::Receiver<()>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.saves
            .send(Box::new(move || {
                let _ = tx.send(());
                None
            }))
            .map_err(|_| "settings save worker stopped".to_string())?;
        Ok(rx)
    }

    pub fn has_stream(&self) -> bool {
        !self.streams.is_empty()
    }

    /// How many streams are live: at most one per open tab.
    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    pub fn execute(&mut self, effect: Effect, ctx: &Context, editor: &mut Editor) -> Flow {
        let generation = ctx.generation.clone();
        match effect {
            Effect::FetchConfig(request) => {
                let barrier = self.save_barrier();
                let deadline = self.save_wait;
                let client = self.client.clone();
                let workspace = ctx.workspace.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = match wait_for_saves(barrier, deadline).await {
                        Ok(()) => client.settings(&workspace).await,
                        Err(error) => Err(error),
                    };
                    let _ = tx
                        .send(ClientEvent::ConfigLoaded {
                            generation,
                            request,
                            result,
                        })
                        .await;
                });
            }
            Effect::WriteConfig(request) => {
                let barrier = self.save_barrier();
                let deadline = self.save_wait;
                let client = self.client.clone();
                let workspace = ctx.workspace.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = match wait_for_saves(barrier, deadline).await {
                        Ok(()) => client.write_setting(&workspace, &request).await,
                        Err(error) => Err(crate::config::SettingsError::Other(error)),
                    };
                    let _ = tx
                        .send(ClientEvent::ConfigWritten {
                            generation,
                            key: request.key,
                            value: request.value,
                            result,
                        })
                        .await;
                });
            }
            Effect::TestGateway(name) => {
                let client = self.client.clone();
                let workspace = ctx.workspace.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = client.test_gateway(&workspace, &name).await;
                    let _ = tx
                        .send(ClientEvent::GatewayTested {
                            generation,
                            name,
                            result,
                        })
                        .await;
                });
            }
            Effect::ApplyConfigTheme(_) | Effect::LeaveConfig => {}
            Effect::UnwatchChild(child_session_id) => {
                self.streams.retain(|s| {
                    let gone = s.child_session_id.as_ref() == Some(&child_session_id);
                    if gone {
                        s.cancel.cancel();
                    }
                    !gone
                });
            }
            Effect::WatchChild {
                child_session_id,
                generation,
                ..
            } => {
                if self
                    .streams
                    .iter()
                    .any(|s| s.child_session_id.as_ref() == Some(&child_session_id))
                {
                    return Flow::Continue;
                }
                let cancel = CancellationToken::new();
                let mut events = stream::subscribe(
                    self.client.clone(),
                    child_session_id.clone(),
                    None,
                    cancel.clone(),
                );
                let (tx, stop, child, tag) = (
                    self.tx.clone(),
                    cancel.clone(),
                    child_session_id.clone(),
                    generation.clone(),
                );
                tokio::spawn(async move {
                    loop {
                        let next = tokio::select! { _ = stop.cancelled() => break, next = events.next() => next };
                        match next {
                            Some(StreamEvent::Envelope(envelope)) => {
                                if tx
                                    .send(ClientEvent::ChildEnvelope {
                                        generation: tag.clone(),
                                        child_session_id: child.clone(),
                                        envelope,
                                    })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            None => break,
                            _ => {}
                        }
                    }
                });
                self.streams.push(ActiveStream {
                    cancel,
                    generation,
                    child_session_id: Some(child_session_id),
                });
            }
            Effect::FetchModels => {
                self.request += 1;
                let request = self.request;
                let (client, workspace) = (self.client.clone(), ctx.workspace.clone());
                self.spawn_event(async move {
                    ClientEvent::Models {
                        workspace: workspace.clone(),
                        request,
                        generation,
                        result: client.models(&workspace).await,
                    }
                });
            }
            Effect::FetchAgents(session_id) => {
                self.request += 1;
                let request = self.request;
                let (client, workspace) = (self.client.clone(), ctx.workspace.clone());
                self.spawn_event(async move {
                    let result = client.agents(&workspace, session_id.as_deref()).await;
                    ClientEvent::Agents {
                        workspace: workspace.clone(),
                        request,
                        generation,
                        session_id,
                        result,
                    }
                });
            }
            Effect::FetchLayers => {
                self.request += 1;
                let request = self.request;
                let (client, workspace) = (self.client.clone(), ctx.workspace.clone());
                self.spawn_event(async move {
                    ClientEvent::Layers {
                        workspace: workspace.clone(),
                        request,
                        generation,
                        result: client.layers(&workspace).await,
                    }
                });
            }
            Effect::FetchMcp => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Mcp {
                        generation,
                        result: client.mcp().await,
                    }
                });
            }
            Effect::FetchSkills(session_id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    let result = client.skills(&session_id).await.map(|mut body| {
                        for skill in &mut body.skills {
                            skill.name = strip_controls(&skill.name);
                            skill.description = strip_controls(&skill.description);
                        }
                        body
                    });
                    ClientEvent::Skills { generation, result }
                });
            }
            Effect::ListSessions => {
                let (client, workspace) = (self.client.clone(), ctx.workspace.clone());
                self.spawn_event(async move {
                    ClientEvent::Sessions {
                        generation,
                        result: client.sessions(&workspace).await,
                    }
                });
            }
            Effect::DeleteSession(session_id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::SessionDeleted {
                        generation,
                        result: client.delete_session(&session_id).await,
                        session_id,
                    }
                });
            }
            Effect::Create(request) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Created {
                        generation,
                        result: client.create(request).await,
                    }
                });
            }
            Effect::Resume(id) => {
                let (client, workspace) = (self.client.clone(), ctx.workspace.clone());
                self.spawn_event(async move {
                    ClientEvent::Resumed {
                        generation,
                        result: client.resume(&workspace, &id).await,
                    }
                });
            }
            Effect::FetchMetadata(id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Metadata {
                        generation,
                        result: client.summary(&id).await,
                    }
                });
            }
            Effect::FetchChildTerminalMetadata(id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    let mut result = Err("could not refresh the subagent's terminal state".into());
                    for attempt in 0..4 {
                        result = match tokio::time::timeout(
                            std::time::Duration::from_secs(1),
                            client.summary(&id),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => {
                                Err("timed out refreshing the subagent's terminal state".into())
                            }
                        };
                        if result.as_ref().is_ok_and(|m| {
                            crate::state::ChildStatus::from_wire(
                                m.child_status.as_deref().unwrap_or(""),
                            )
                            .terminal()
                        }) {
                            break;
                        }
                        if attempt < 3 {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                    }
                    ClientEvent::Metadata { generation, result }
                });
            }
            Effect::FetchContext { session_id, epoch } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Context {
                        generation,
                        epoch,
                        result: client.context(&session_id).await,
                    }
                });
            }
            Effect::FetchLedger(session_id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Ledger {
                        generation,
                        result: client.ledger(&session_id).await,
                    }
                });
            }
            Effect::FetchMemory(session_id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Memory {
                        generation,
                        result: client.session_memory(&session_id).await.map(|items| {
                            items
                                .into_iter()
                                .map(|item| crate::state::MemoryEntry {
                                    id: item.id,
                                    title: item.current.title,
                                    scope: scope_word(item.scope).to_owned(),
                                })
                                .collect()
                        }),
                    }
                });
            }
            Effect::Subscribe { session_id, cursor } => {
                self.subscribe(session_id, cursor, generation);
            }
            Effect::Unsubscribe => self.cancel_stream(&generation),
            // Legacy variant (never emitted by the reducer): no editor revision to echo.
            Effect::Send(request) => self.send(request, 0, ctx),
            Effect::SendAt { request, revision } => self.send(request, revision, ctx),
            Effect::SendWithAttachments {
                request,
                revision,
                attachments,
                send,
            } => self.send_with_attachments(request, revision, attachments, send, ctx),
            Effect::CheckAttachment { path, revision } => {
                let workspace = ctx.workspace.clone();
                let home = self.host.home_dir();
                self.spawn_event(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        check_attachment(&path, &workspace, home.as_deref())
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("could not read the file: {e}")));
                    ClientEvent::AttachmentChecked {
                        generation,
                        revision,
                        result,
                    }
                });
            }
            Effect::PasteImage { revision } => {
                self.spawn_event(async move {
                    let result = tokio::task::spawn_blocking(|| {
                        let image = super::desktop::clipboard_image()?;
                        let extension = super::desktop::extension(image.media_type);
                        let path = super::desktop::private_file(extension, &image.bytes)?;
                        Ok(PendingAttachment {
                            path,
                            name: format!("clipboard.{extension}"),
                            size: image.bytes.len() as u64,
                            uploaded: None,
                        })
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("could not read the clipboard: {e}")));
                    ClientEvent::AttachmentChecked {
                        generation,
                        revision,
                        result,
                    }
                });
            }
            Effect::OpenImage {
                session_id,
                number,
                image,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    let result = match client.attachment(&session_id, &image.attachment_id).await {
                        Ok(bytes) => tokio::task::spawn_blocking(move || {
                            let path = super::desktop::private_file(
                                super::desktop::extension(&image.media_type),
                                &bytes,
                            )?;
                            super::desktop::open(&path)?;
                            Ok(format!("image {number} opened in the system viewer"))
                        })
                        .await
                        .unwrap_or_else(|e| Err(e.to_string())),
                        Err(e) => Err(e),
                    }
                    .map_err(|e| format!("image {number} could not be opened: {e}"));
                    ClientEvent::ImageOpened { generation, result }
                });
            }
            Effect::AnswerPermission {
                session_id,
                request_id,
                answer,
                binding,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::PermissionAnswered {
                        generation,
                        result: client
                            .answer_permission_bound(
                                &session_id,
                                &request_id,
                                answer,
                                binding.as_ref(),
                            )
                            .await,
                        request_id,
                    }
                });
            }
            Effect::AnswerQuestion {
                session_id,
                answer,
                revision,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::QuestionAnswered {
                        generation,
                        call_id: answer.question_call_id.clone(),
                        revision,
                        result: client
                            .answer_question(&session_id, answer)
                            .await
                            .map_err(|e| format!("{e:?}")),
                    }
                });
            }
            Effect::SubmitSecret {
                session_id,
                call_id,
                name,
                submission,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    // The value is in `submission` until this request is built; nothing logs it.
                    let result = client
                        .submit_secret(&session_id, &call_id, &submission)
                        .await;
                    drop(submission);
                    ClientEvent::SecretAnswered {
                        generation,
                        call_id,
                        name,
                        result,
                    }
                });
            }
            Effect::ListSecrets(session_id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::SecretsListed {
                        generation,
                        result: client.list_secrets(&session_id).await,
                    }
                });
            }
            Effect::RevokeSecret { session_id, name } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::SecretRevoked {
                        generation,
                        result: client.revoke_secret(&session_id, &name).await,
                        name,
                    }
                });
            }
            Effect::FetchCommands => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Commands {
                        generation,
                        result: client.commands().await,
                    }
                });
            }
            Effect::SetBypass {
                session_id,
                enabled,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::BypassSet {
                        generation,
                        result: client.set_bypass(&session_id, enabled).await,
                    }
                });
            }
            Effect::RunCommand {
                session_id,
                request,
                revision,
                token,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::CommandRan {
                        generation,
                        name: request.name.clone(),
                        revision,
                        token,
                        result: client.run_command(&session_id, request).await,
                    }
                });
            }
            Effect::Stop(id) => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    ClientEvent::Stopped {
                        generation,
                        result: client.stop(&id).await,
                    }
                });
            }
            Effect::ClearEditor { revision } => {
                editor.clear_if_revision(revision);
            }
            Effect::ControlChild {
                parent_session_id,
                child_session_id,
                control,
                pause_token,
            } => {
                let client = self.client.clone();
                self.spawn_event(async move {
                    let result = match control {
                        crate::protocol::ChildControl::Stop => {
                            client.stop(&child_session_id).await.and_then(|response| {
                                if response.accepted {
                                    Ok(())
                                } else {
                                    Err(format!("stop was refused: {}", response.actor_state))
                                }
                            })
                        }
                        crate::protocol::ChildControl::Continue => {
                            client
                                .continue_child_with_token(
                                    &parent_session_id,
                                    &child_session_id,
                                    pause_token,
                                )
                                .await
                        }
                    };
                    ClientEvent::ChildControlled {
                        generation,
                        child_session_id,
                        control,
                        result,
                        pause_token,
                    }
                });
            }
            Effect::SetEditor { text, revision } => editor.restore(&text, revision),
            Effect::SaveTheme(theme) => {
                // Saves run off-loop in pick order. A failure is shown, not fatal:
                // the theme stays in effect and picking it again retries the save.
                if let Some(dir) = &ctx.config_dir {
                    let dir = dir.clone();
                    let host = self.host.clone();
                    let _ = self.saves.send(Box::new(move || {
                        if let Err(err) = host.save_theme(&dir, theme.id()) {
                            tracing::warn!("cannot save the theme: {err}");
                            let message = format!(
                            "could not confirm theme {} was saved; pick it again to retry: {err}",
                            theme.name()
                        );
                            return Some(ClientEvent::SettingsNotSaved {
                                generation,
                                message,
                            });
                        }
                        None
                    }));
                }
            }
            Effect::SaveFavoriteModels(names) => {
                // Same ordered off-loop worker as the theme; a failure is shown, the list in
                // memory stays and the next toggle saves it again.
                if let Some(dir) = &ctx.config_dir {
                    let dir = dir.clone();
                    let host = self.host.clone();
                    let _ = self.saves.send(Box::new(move || {
                        if let Err(err) = host.save_favorite_models(&dir, &names) {
                            tracing::warn!("cannot save the favorite models: {err}");
                            let message = format!("could not save the favorite models: {err}");
                            return Some(ClientEvent::SettingsNotSaved {
                                generation,
                                message,
                            });
                        }
                        None
                    }));
                }
            }
            Effect::ReadGit => {
                let workspace = std::path::PathBuf::from(&ctx.workspace);
                let host = self.host.clone();
                self.spawn_event(async move {
                    ClientEvent::Git {
                        generation,
                        status: host.read_git(&workspace).await,
                    }
                });
            }
            // Applied by the runtime before it reaches here.
            Effect::ShowVariants { .. } => {}
            Effect::Quit => return Flow::Quit,
        }
        Flow::Continue
    }

    fn send(&mut self, request: SubmitRequest, revision: u64, ctx: &Context) {
        let generation = ctx.generation.clone();
        let Some(id) = ctx.session_id.clone() else {
            let event = submit_event(
                generation,
                revision,
                Err(SubmitFailure::Rejected(
                    "no conversation to send the message to".into(),
                )),
            );
            self.spawn_event(async move { event });
            return;
        };
        let client = self.client.clone();
        self.spawn_event(async move {
            submit_event(
                generation,
                revision,
                client.send(&id, request).await.map_err(classify_send_error),
            )
        });
    }

    /// Uploads each image to the session, then sends `request` with one image block per upload
    /// after its text. The session exists by now (the reducer sends only once it does), which is
    /// why the upload happens here and not at `/attach` time. An upload that fails stops the
    /// send before any message leaves, so the Captain's text and chips stay as they were. Every
    /// image that reached the store is reported first (`AttachmentsUploaded`), so the retry names
    /// it instead of storing a copy. An upload whose answer was lost cannot be reported, and the
    /// server has no route to delete an attachment: those stay until the session is deleted.
    fn send_with_attachments(
        &mut self,
        mut request: SubmitRequest,
        revision: u64,
        attachments: Vec<PendingAttachment>,
        send: u64,
        ctx: &Context,
    ) {
        let generation = ctx.generation.clone();
        let Some(id) = ctx.session_id.clone() else {
            let event = submit_event(
                generation,
                revision,
                Err(SubmitFailure::Rejected(
                    "no conversation to send the message to".into(),
                )),
            );
            self.spawn_event(async move { event });
            return;
        };
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.spawn_event(async move {
            let mut uploads = vec![];
            let mut failure = None;
            for attachment in &attachments {
                let stored = match &attachment.uploaded {
                    Some(earlier) if earlier.session_id == id => earlier.attachment_id.clone(),
                    _ => match upload_one(&client, &id, attachment).await {
                        Ok(image) => {
                            uploads.push((
                                attachment.clone(),
                                Uploaded {
                                    session_id: id.clone(),
                                    attachment_id: image.attachment_id.clone(),
                                },
                            ));
                            image.attachment_id
                        }
                        Err(message) => {
                            failure = Some(message);
                            break;
                        }
                    },
                };
                // The server fills type, size and dimensions from what it stored; the client
                // names only the id.
                request.content.push(ContentBlock::Image(ImageRef {
                    attachment_id: stored,
                    media_type: String::new(),
                    name: String::new(),
                    size: 0,
                    width: 0,
                    height: 0,
                }));
            }
            let result = match failure {
                Some(message) => Err(SubmitFailure::Rejected(message)),
                None => client.send(&id, request).await.map_err(classify_send_error),
            };
            // Sent from this task before the send's own outcome, so the reducer records the
            // stored ids while the images still count as in flight. An accepted message drops
            // its images from the tab: nothing to reuse then.
            if result.is_err() && !uploads.is_empty() {
                let _ = tx
                    .send(ClientEvent::AttachmentsUploaded {
                        generation: generation.clone(),
                        send,
                        uploads,
                    })
                    .await;
            }
            submit_event(generation, revision, result)
        });
    }

    /// Starts the stream of the tab tagged `generation`, replacing the one it had.
    fn subscribe(&mut self, session_id: String, cursor: Option<u64>, generation: Generation) {
        self.streams.retain(|s| {
            let gone = s.generation == generation && s.child_session_id.is_none();
            if gone {
                s.cancel.cancel();
            }
            !gone
        });
        let cancel = CancellationToken::new();
        let mut events = stream::subscribe(self.client.clone(), session_id, cursor, cancel.clone());
        let (tx, stop, tag) = (self.tx.clone(), cancel.clone(), generation.clone());
        tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    _ = stop.cancelled() => break,
                    next = events.next() => next,
                };
                match next {
                    Some(event) => {
                        if tx.send(client_event(&tag, event)).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        });
        self.streams.push(ActiveStream {
            cancel,
            generation,
            child_session_id: None,
        });
    }

    fn spawn_event(&self, work: impl Future<Output = ClientEvent> + Send + 'static) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(work.await).await;
        });
    }
}

/// Reads the file again at send time (it may have changed since `/attach`) and uploads it.
async fn upload_one(
    client: &Client,
    session_id: &str,
    attachment: &PendingAttachment,
) -> Result<ImageRef, String> {
    let path = attachment.path.clone();
    let name = attachment.name.clone();
    let read = tokio::task::spawn_blocking(move || read_attachment(&path))
        .await
        .map_err(|e| format!("could not read {name}: {e}"))?;
    let bytes = read.map_err(|e| format!("{}: {e}", attachment.name))?;
    client
        .upload_attachment(session_id, &attachment.name, bytes)
        .await
        .map_err(|e| format!("could not upload {}: {e}", attachment.name))
}

/// The bytes of an attached file, refusing one that grew past the limit or was emptied since it
/// was attached: an empty upload would only fail later, at the server, with a less clear error.
fn read_attachment(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read the file: {e}"))?;
    let mut bytes = Vec::new();
    // One byte more than allowed, so a file over the limit is told from one at it without
    // reading all of an arbitrarily large file.
    file.take(MAX_ATTACHMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read the file: {e}"))?;
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(too_big(bytes.len() as u64));
    }
    if bytes.is_empty() {
        return Err("the file is empty; was it truncated after /attach?".into());
    }
    Ok(bytes)
}

fn too_big(size: u64) -> String {
    format!(
        "{} is over the {} limit; downscale the image first",
        human_size(size),
        human_size(MAX_ATTACHMENT_BYTES)
    )
}

/// What `/attach <path>` names: `~` is the home folder, a relative path is relative to the
/// workspace, and a path pasted with quotes (drag and drop into a terminal) loses them. Only the
/// file's metadata is read here; its bytes are read when the message is sent. The type is not
/// judged: the server detects it from the bytes and refuses what is not an image.
pub(super) fn check_attachment(
    typed: &str,
    workspace: &str,
    home: Option<&std::path::Path>,
) -> Result<PendingAttachment, String> {
    let typed = typed.trim();
    let unquoted = ['"', '\'']
        .iter()
        .find_map(|q| {
            typed
                .strip_prefix(*q)
                .and_then(|rest| rest.strip_suffix(*q))
        })
        .unwrap_or(typed);
    if unquoted.is_empty() {
        return Err("usage: /attach <path to an image>".into());
    }
    let mut path = if unquoted == "~" || unquoted.starts_with("~/") {
        match home {
            Some(home) => home.join(unquoted.trim_start_matches('~').trim_start_matches('/')),
            None => return Err("cannot expand ~: the home folder is unknown".into()),
        }
    } else {
        std::path::PathBuf::from(unquoted)
    };
    if path.is_relative() {
        path = std::path::Path::new(workspace).join(path);
    }
    let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() == 0 {
        return Err(format!("{} is empty", path.display()));
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!("{}: {}", path.display(), too_big(meta.len())));
    }
    let name = path
        .file_name()
        .map(|n| crate::reducer::strip_controls(&n.to_string_lossy()))
        .filter(|n| !n.is_empty())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    Ok(PendingAttachment {
        path,
        name,
        size: meta.len(),
        uploaded: None,
    })
}

impl Drop for Executor {
    fn drop(&mut self) {
        self.cancel_streams();
    }
}

/// A stream report as the event the reducer applies, tagged with the tab's `generation`.
fn client_event(generation: &Generation, event: StreamEvent) -> ClientEvent {
    let generation = generation.clone();
    match event {
        StreamEvent::Connected => ClientEvent::StreamConnected { generation },
        StreamEvent::Envelope(envelope) => ClientEvent::Envelope {
            generation,
            envelope,
        },
        StreamEvent::Resync => ClientEvent::Resync { generation },
        StreamEvent::Disconnected => ClientEvent::StreamDisconnected { generation },
        StreamEvent::Reconnecting => ClientEvent::Reconnecting { generation },
        StreamEvent::ProtocolError(message) => ClientEvent::ProtocolError {
            generation,
            message,
        },
    }
}

/// How long a Settings request waits for theme or favorites saves queued before it. Such a save
/// can itself wait on `config.json.lock` held by another WithNav process; past this the request
/// fails like any unreachable server (staged changes kept, ctrl+s retries) instead of leaving
/// `/config` loading or writing forever. It never goes ahead without the barrier: that would let
/// an older queued theme land after a newer `/config` write.
const SAVE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

async fn wait_for_saves(
    barrier: Result<tokio::sync::oneshot::Receiver<()>, String>,
    deadline: std::time::Duration,
) -> Result<(), String> {
    match tokio::time::timeout(deadline, barrier?).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err("settings save worker stopped".to_string()),
        Err(_) => Err(format!(
            "an earlier theme or favorites save is still waiting for config.json after {} s; \
             try again",
            deadline.as_secs()
        )),
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use crate::{config::WriteRequest, theme::ThemeId};
    use serde_json::json;
    use std::time::Duration;

    #[tokio::test]
    async fn queued_theme_save_precedes_settings_get_and_put_value_is_final() {
        let dir = tempfile::tempdir().unwrap();
        let saved_dir = dir.path().to_path_buf();
        let (observed, mut requests) = mpsc::unbounded_channel();
        let app = axum::Router::new().route(
            "/v1/settings",
            axum::routing::get({
                let dir = saved_dir.clone();
                let observed = observed.clone();
                move || {
                    let dir = dir.clone();
                    let observed = observed.clone();
                    async move {
                        let theme = crate::test_host::saved_theme(&dir);
                        observed.send(("GET", theme)).unwrap();
                        axum::Json(json!({"revision":"read", "paths":{"config":"config.json","models":null,"agents":[]},"fields":[],"gateways":[]}))
                    }
                }
            }).put({
                let dir = saved_dir.clone();
                move |axum::Json(request): axum::Json<serde_json::Value>| {
                    let dir = dir.clone();
                    let observed = observed.clone();
                    async move {
                        let theme = crate::test_host::saved_theme(&dir);
                        observed.send(("PUT", theme)).unwrap();
                        crate::test_host::FileHost.save_theme(&dir, request["value"].as_str().unwrap()).unwrap();
                        axum::Json(json!({"revision":"written", "paths":{"config":"config.json","models":null,"agents":[]},"fields":[],"gateways":[]}))
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (tx, mut events) = mpsc::channel(10);
        let mut executor = Executor::new(
            Client::new(url, None),
            tx,
            Arc::new(crate::test_host::FileHost),
        );
        let ctx = Context {
            generation: Generation(0),
            session_id: None,
            workspace: "/ws".into(),
            config_dir: Some(saved_dir.clone()),
        };
        let mut editor = Editor::default();
        for (effect, method, old_theme) in [
            (Effect::FetchConfig(1), "GET", ThemeId::AyuLight),
            (
                Effect::WriteConfig(WriteRequest {
                    revision: "read".into(),
                    key: "tui.theme".into(),
                    value: json!("nord-dark"),
                }),
                "PUT",
                ThemeId::NordLight,
            ),
        ] {
            let (release, blocked) = std::sync::mpsc::channel();
            let (started, ready) = tokio::sync::oneshot::channel();
            executor
                .saves
                .send(Box::new(move || {
                    started.send(()).unwrap();
                    blocked.recv().unwrap();
                    None
                }))
                .unwrap();
            ready.await.unwrap();
            executor.execute(Effect::SaveTheme(old_theme), &ctx, &mut editor);
            executor.execute(effect, &ctx, &mut editor);
            let premature_request =
                tokio::time::timeout(Duration::from_millis(50), requests.recv()).await;
            release.send(()).unwrap();
            assert!(
                premature_request.is_err(),
                "HTTP must wait for queued saves"
            );
            let (actual_method, theme) =
                tokio::time::timeout(Duration::from_secs(10), requests.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(actual_method, method);
            assert_eq!(theme.as_deref(), Some(old_theme.id()));
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .unwrap()
                .unwrap();
            match event {
                ClientEvent::ConfigLoaded {
                    request: 1,
                    result: Ok(_),
                    ..
                } if method == "GET" => {}
                ClientEvent::ConfigWritten { result: Ok(_), .. } if method == "PUT" => {}
                other => panic!("unexpected settings result: {other:?}"),
            }
        }
        executor.flush_saves().await;
        assert_eq!(
            crate::test_host::saved_theme(&saved_dir).as_deref(),
            Some("nord-dark")
        );
        server.abort();
    }

    #[tokio::test]
    async fn blocked_save_worker_fails_settings_requests_in_bounded_time_then_retry_works() {
        let (observed, mut requests) = mpsc::unbounded_channel::<&'static str>();
        let body = json!({"revision":"r", "paths":{"config":"config.json","models":null,"agents":[]},"fields":[],"gateways":[]});
        let app = axum::Router::new().route(
            "/v1/settings",
            axum::routing::get({
                let observed = observed.clone();
                let body = body.clone();
                move || {
                    observed.send("GET").unwrap();
                    let body = body.clone();
                    async move { axum::Json(body) }
                }
            })
            .put({
                let observed = observed.clone();
                move || {
                    observed.send("PUT").unwrap();
                    let body = body.clone();
                    async move { axum::Json(body) }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (tx, mut events) = mpsc::channel(10);
        let mut executor = Executor::new(
            Client::new(url, None),
            tx,
            Arc::new(crate::test_host::FileHost),
        );
        executor.save_wait = Duration::from_millis(100);
        let ctx = Context {
            generation: Generation(0),
            session_id: None,
            workspace: "/ws".into(),
            config_dir: None,
        };
        let mut editor = Editor::default();
        async fn next_event(events: &mut mpsc::Receiver<ClientEvent>) -> ClientEvent {
            tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("a settings result arrives in bounded time")
                .unwrap()
        }

        // A save stuck behind config.json.lock held by another process.
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let (started, ready) = tokio::sync::oneshot::channel();
        executor
            .saves
            .send(Box::new(move || {
                started.send(()).unwrap();
                blocked.recv().unwrap();
                None
            }))
            .unwrap();
        ready.await.unwrap();

        executor.execute(Effect::FetchConfig(1), &ctx, &mut editor);
        match next_event(&mut events).await {
            ClientEvent::ConfigLoaded {
                request: 1,
                result: Err(error),
                ..
            } => assert!(error.contains("still waiting"), "{error}"),
            other => panic!("expected a bounded load failure, got {other:?}"),
        }
        let write = WriteRequest {
            revision: "r".into(),
            key: "tui.theme".into(),
            value: json!("nord-dark"),
        };
        executor.execute(Effect::WriteConfig(write.clone()), &ctx, &mut editor);
        match next_event(&mut events).await {
            ClientEvent::ConfigWritten { result: Err(_), .. } => {}
            other => panic!("expected a bounded write failure, got {other:?}"),
        }
        assert!(
            requests.try_recv().is_err(),
            "no HTTP request may pass the barrier while an earlier save is pending"
        );

        // Once the earlier save finishes, the same requests go through.
        release.send(()).unwrap();
        executor.flush_saves().await;
        executor.execute(Effect::FetchConfig(2), &ctx, &mut editor);
        match next_event(&mut events).await {
            ClientEvent::ConfigLoaded {
                request: 2,
                result: Ok(_),
                ..
            } => {}
            other => panic!("expected the retried load to succeed, got {other:?}"),
        }
        executor.execute(Effect::WriteConfig(write), &ctx, &mut editor);
        match next_event(&mut events).await {
            ClientEvent::ConfigWritten { result: Ok(_), .. } => {}
            other => panic!("expected the retried write to succeed, got {other:?}"),
        }
        assert_eq!(requests.recv().await, Some("GET"));
        assert_eq!(requests.recv().await, Some("PUT"));
        server.abort();
    }
}

/// Why a message POST failed, as far as the loop cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SubmitFailure {
    /// The message was not delivered; the draft can be sent again.
    Rejected(String),
    /// The request may have reached the server; the draft stays and the user
    /// must check the conversation before sending again.
    Uncertain(String),
}

/// The scope word the memory section shows next to a title.
fn scope_word(scope: withnav_client_api::memory::Scope) -> &'static str {
    use withnav_client_api::memory::Scope;
    match scope {
        Scope::Global => "global",
        Scope::Group => "group",
        Scope::Project => "project",
        Scope::Session => "session",
    }
}

/// The one place that adapts the client's send error to `SubmitFailure`.
pub(super) fn classify_send_error(err: withnav_client::client::SendError) -> SubmitFailure {
    use withnav_client::client::SendError;
    match err {
        SendError::Rejected(m) => SubmitFailure::Rejected(m),
        SendError::Uncertain(m) => SubmitFailure::Uncertain(m),
    }
}

/// Turns the outcome of a message POST into the event the reducer gets:
/// a rejection is a failed `Submitted`, an uncertain delivery is
/// `DeliveryUncertain` (the draft is never retried automatically).
pub(super) fn submit_event(
    generation: Generation,
    revision: u64,
    result: Result<SubmitResponse, SubmitFailure>,
) -> ClientEvent {
    match result {
        Ok(_) | Err(SubmitFailure::Rejected(_)) => ClientEvent::Submitted {
            generation,
            revision,
            result: result.map_err(|e| match e {
                SubmitFailure::Rejected(m) | SubmitFailure::Uncertain(m) => m,
            }),
        },
        Err(SubmitFailure::Uncertain(_)) => ClientEvent::DeliveryUncertain { generation },
    }
}

#[cfg(test)]
mod stream_event_tests {
    use super::*;
    use serde_json::json;
    use ulid::Ulid;
    use withnav_client_api::event::{EventEnvelope, EventKind};

    /// Every stream report must reach the reducer tagged with the subscriber's generation, or a
    /// stale stream could apply events to a tab that has moved on.
    #[test]
    fn every_stream_event_carries_the_subscribers_generation() {
        let tag = Generation(7);
        let envelope = EventEnvelope::new(Ulid::generate(), 3, EventKind::TurnStart, json!({}));

        assert_eq!(
            client_event(&tag, StreamEvent::Connected),
            ClientEvent::StreamConnected {
                generation: Generation(7)
            }
        );
        assert_eq!(
            client_event(&tag, StreamEvent::Envelope(envelope.clone())),
            ClientEvent::Envelope {
                generation: Generation(7),
                envelope
            }
        );
        assert_eq!(
            client_event(&tag, StreamEvent::Resync),
            ClientEvent::Resync {
                generation: Generation(7)
            }
        );
        assert_eq!(
            client_event(&tag, StreamEvent::Disconnected),
            ClientEvent::StreamDisconnected {
                generation: Generation(7)
            }
        );
        assert_eq!(
            client_event(&tag, StreamEvent::Reconnecting),
            ClientEvent::Reconnecting {
                generation: Generation(7)
            }
        );
        assert_eq!(
            client_event(&tag, StreamEvent::ProtocolError("bad frame".into())),
            ClientEvent::ProtocolError {
                generation: Generation(7),
                message: "bad frame".into()
            }
        );
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::read_attachment;

    // Given a file emptied between /attach and send
    // Then reading it for upload fails instead of uploading zero bytes
    #[test]
    fn an_attachment_emptied_since_attach_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        std::fs::write(&path, b"").unwrap();
        let error = read_attachment(&path).unwrap_err();
        assert!(error.contains("empty"), "{error}");
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(read_attachment(&path).unwrap(), b"x");
    }
}
