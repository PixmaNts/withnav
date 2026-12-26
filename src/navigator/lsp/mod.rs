//! The Language Server face of the navigator: the `LanguageServer`
//! implementation and the custom `navigator/*` methods, thin adapters over
//! the [`Runtime`](crate::navigator::runtime::Runtime), plus the service
//! registration shared by the binary and the tests. Also hosts the wire
//! types ([`protocol`]) and URI conversion ([`uri`]).

pub mod protocol;
pub mod uri;

use std::sync::Arc;

use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::{
    DidChangeConfigurationParams, DidChangeTextDocumentParams, DidChangeWorkspaceFoldersParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    InitializeParams, InitializeResult, InitializedParams, OneOf, ServerCapabilities, ServerInfo,
    TextDocumentSyncCapability, TextDocumentSyncKind, WorkspaceFoldersServerCapabilities,
    WorkspaceServerCapabilities,
};
use tower_lsp_server::{Client, ClientSocket, LanguageServer, LspService, Server};

use crate::navigator::NavigatorDeps;
use crate::navigator::runtime::Runtime;
use protocol::{
    ConversationParams, DiagnosticsParams, FeedbackParams, InlineCompletionParams,
    InlineCompletionResult, IntentParams, ReflexShownParams,
};
use uri::uri_to_path;

pub struct NavigatorBackend {
    runtime: Arc<Runtime>,
}

impl Drop for NavigatorBackend {
    fn drop(&mut self) {
        self.runtime.detach();
    }
}

impl NavigatorBackend {
    pub fn new(client: Client, deps: NavigatorDeps) -> Self {
        Self {
            runtime: Runtime::new(client, deps),
        }
    }

    /// The runtime this service drives; [`serve`] keeps a handle to detach it at exit.
    pub(crate) fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }
}

impl LanguageServer for NavigatorBackend {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        if let Some(options) = &params.initialization_options {
            self.runtime.apply_config(options.clone()).await;
        }
        #[allow(deprecated)]
        let from_root = params.root_uri.as_ref().and_then(uri_to_path);
        let from_folders: Vec<_> = params
            .workspace_folders
            .iter()
            .flatten()
            .filter_map(|f| uri_to_path(&f.uri))
            .collect();
        self.runtime.set_workspace(from_root, from_folders).await;
        self.runtime.register_after_initialize().await;
        self.runtime.report_disabled_layers().await;
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                workspace: Some(WorkspaceServerCapabilities {
                    workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                        supported: Some(true),
                        change_notifications: Some(OneOf::Left(true)),
                    }),
                    file_operations: None,
                }),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "withnav-navigator".to_string(),
                version: Some(env!("WITHNAV_VERSION").to_string()),
            }),
            ..InitializeResult::default()
        })
    }

    async fn shutdown(&self) -> Result<()> {
        self.runtime.detach();
        Ok(())
    }

    /// `initialized`: announce the cognition chat server's endpoint when the
    /// binary started one, so the extension can bridge the chat panel.
    async fn initialized(&self, _params: InitializedParams) {
        self.runtime.report_startup_warnings().await;
        self.runtime.announce_server_info().await;
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        self.runtime.on_did_open(params).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        self.runtime.on_did_change(params).await;
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        self.runtime.on_did_save(params).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.runtime.on_did_close(params).await;
    }

    async fn did_change_workspace_folders(&self, params: DidChangeWorkspaceFoldersParams) {
        let paths = |folders: Vec<tower_lsp_server::ls_types::WorkspaceFolder>| {
            folders
                .iter()
                .filter_map(|f| uri_to_path(&f.uri))
                .collect::<Vec<_>>()
        };
        self.runtime
            .change_workspace_folders(paths(params.event.added), paths(params.event.removed))
            .await;
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        self.runtime.apply_config(params.settings).await;
    }
}

// Custom client->server notifications, wired as custom JSON-RPC methods in
// `build_service`. They must be inherent async methods on the backend to
// satisfy the custom_method signature.
impl NavigatorBackend {
    pub async fn feedback(&self, params: FeedbackParams) {
        self.runtime.on_feedback(params).await;
    }

    pub async fn diagnostics(&self, params: DiagnosticsParams) {
        self.runtime.on_diagnostics(params).await;
    }

    pub async fn intent(&self, params: IntentParams) {
        self.runtime.on_intent(params).await;
    }

    /// `withnav/inlineCompletion`: ghost-text request from the extension's
    /// inline-completion provider. The reflex layer answers or returns an
    /// empty item list.
    pub async fn inline_completion(
        &self,
        params: InlineCompletionParams,
    ) -> Result<InlineCompletionResult> {
        Ok(self.runtime.inline_completion(params).await)
    }

    pub async fn reflex_shown(&self, params: ReflexShownParams) {
        self.runtime.on_reflex_shown(params).await;
    }

    pub async fn conversation(&self, params: ConversationParams) {
        self.runtime.on_conversation(params).await;
    }
}

/// Builds the [`LspService`] for a navigator backend. Split from [`serve`] so
/// the binary and the tests share the exact same wiring.
pub fn build_service(deps: NavigatorDeps) -> (LspService<NavigatorBackend>, ClientSocket) {
    LspService::build(move |client| NavigatorBackend::new(client, deps))
        .custom_method("navigator/feedback", NavigatorBackend::feedback)
        .custom_method("navigator/diagnostics", NavigatorBackend::diagnostics)
        .custom_method("navigator/intent", NavigatorBackend::intent)
        .custom_method(
            "navigator/inlineCompletion",
            NavigatorBackend::inline_completion,
        )
        .custom_method("navigator/reflexShown", NavigatorBackend::reflex_shown)
        .custom_method("withnav/feedback", NavigatorBackend::feedback)
        .custom_method("withnav/diagnostics", NavigatorBackend::diagnostics)
        .custom_method("withnav/intent", NavigatorBackend::intent)
        .custom_method(
            "withnav/inlineCompletion",
            NavigatorBackend::inline_completion,
        )
        .custom_method("withnav/reflexShown", NavigatorBackend::reflex_shown)
        .custom_method("withnav/conversation", NavigatorBackend::conversation)
        .finish()
}

struct ServeDetachGuard {
    runtime: Arc<Runtime>,
}

impl Drop for ServeDetachGuard {
    fn drop(&mut self) {
        self.runtime.detach();
    }
}

struct EofReader<R> {
    inner: R,
    runtime: Arc<Runtime>,
    seen_eof: bool,
}

impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for EofReader<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let res = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if !self.seen_eof {
            let finished = match &res {
                std::task::Poll::Ready(Err(_)) => true,
                std::task::Poll::Ready(Ok(())) => {
                    buf.remaining() > 0 && buf.filled().len() == before
                }
                std::task::Poll::Pending => false,
            };
            if finished {
                self.seen_eof = true;
                self.runtime.detach();
            }
        }
        res
    }
}

/// Serves the navigator over the given in/out streams until the client exits.
/// Used by the binary (stdio) and by the integration tests (duplex streams).
pub async fn serve<I, O>(input: I, output: O, deps: NavigatorDeps)
where
    I: tokio::io::AsyncRead + Unpin + Send + 'static,
    O: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (service, socket) = build_service(deps);
    let runtime = Arc::clone(service.inner().runtime());
    let _guard = ServeDetachGuard {
        runtime: runtime.clone(),
    };
    let input = EofReader {
        inner: input,
        runtime,
        seen_eof: false,
    };
    Server::new(input, output, socket).serve(service).await;
}
