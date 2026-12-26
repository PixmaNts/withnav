//! Serialized HTTP/SSE contracts and messages exchanged by the TUI runtime; no transport execution.
use withnav_client_api::event::EventEnvelope;
pub use withnav_client_api::protocol::{
    AgentEntry, AgentsBody, ApiKind, BypassResponse, CommandRequest, CommandResponse, CommandsBody,
    ContextSnapshot, CreateSessionRequest, CreateSessionResponse, Discrepancy, LastUsage,
    LayerEntry, LayersBody, ModelChanged, ModelEntry, ModelIdentity, ModelsBody, PermissionAnswer,
    Selection, ServerCommand, SessionListBody, SessionListEntry, SessionMetadata, StopResponse,
    SubmitRequest, SubmitResponse,
};
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Generation(pub u64);
pub use withnav_client::client::{AnswerError, PermissionBinding};
#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    BypassSet {
        generation: Generation,
        result: Result<BypassResponse, String>,
    },
    ConfigLoaded {
        generation: Generation,
        request: u64,
        result: Result<super::config::SettingsBody, String>,
    },
    ConfigWritten {
        generation: Generation,
        key: String,
        value: serde_json::Value,
        result: Result<super::config::SettingsBody, super::config::SettingsError>,
    },
    GatewayTested {
        generation: Generation,
        name: String,
        result: Result<super::config::GatewayTest, String>,
    },
    Agents {
        generation: Generation,
        workspace: String,
        request: u64,
        session_id: Option<String>,
        result: Result<AgentsBody, String>,
    },
    Layers {
        generation: Generation,
        workspace: String,
        request: u64,
        result: Result<LayersBody, String>,
    },
    Mcp {
        generation: Generation,
        result: Result<withnav_client_api::event::McpStatus, String>,
    },
    Skills {
        generation: Generation,
        result: Result<withnav_client_api::event::SkillsBody, String>,
    },
    ChildEnvelope {
        generation: Generation,
        child_session_id: String,
        envelope: EventEnvelope,
    },
    Envelope {
        generation: Generation,
        envelope: EventEnvelope,
    },
    Resync {
        generation: Generation,
    },
    StreamConnected {
        generation: Generation,
    },
    StreamDisconnected {
        generation: Generation,
    },
    Reconnecting {
        generation: Generation,
    },
    Models {
        generation: Generation,
        workspace: String,
        request: u64,
        result: Result<ModelsBody, String>,
    },
    Sessions {
        generation: Generation,
        result: Result<SessionListBody, String>,
    },
    SessionDeleted {
        generation: Generation,
        session_id: String,
        result: Result<bool, String>,
    },
    Created {
        generation: Generation,
        result: Result<CreateSessionResponse, String>,
    },
    Resumed {
        generation: Generation,
        result: Result<CreateSessionResponse, String>,
    },
    Metadata {
        generation: Generation,
        result: Result<SessionMetadata, String>,
    },
    Context {
        generation: Generation,
        /// The conversation's context epoch when the fetch was issued.
        epoch: u64,
        result: Result<ContextSnapshot, String>,
    },
    /// The answer to `Effect::FetchLedger`.
    Ledger {
        generation: Generation,
        result: Result<withnav_client_api::ledger::SessionLedger, String>,
    },
    /// The answer to `Effect::FetchMemory`.
    Memory {
        generation: Generation,
        result: Result<Vec<crate::state::MemoryEntry>, String>,
    },
    Submitted {
        generation: Generation,
        revision: u64,
        result: Result<SubmitResponse, String>,
    },
    /// A file named by `/attach` was looked at on disk: its chip, or why it is refused.
    AttachmentChecked {
        generation: Generation,
        /// The tab's `attachments_revision` when the check was asked for.
        revision: u64,
        result: Result<crate::state::PendingAttachment, String>,
    },
    /// Images of a failed `SendWithAttachments` that reached the server's attachment store,
    /// reported before its failed `Submitted` or `DeliveryUncertain`, so a retry reuses them.
    AttachmentsUploaded {
        generation: Generation,
        /// The `send` of the `SendWithAttachments`.
        send: u64,
        uploads: Vec<(crate::state::PendingAttachment, crate::state::Uploaded)>,
    },
    /// An image of the transcript was handed to the system viewer, or why it could not be.
    ImageOpened {
        generation: Generation,
        result: Result<String, String>,
    },
    /// A permission answer came back.
    PermissionAnswered {
        generation: Generation,
        request_id: String,
        result: Result<(), AnswerError>,
    },
    QuestionAnswered {
        generation: Generation,
        call_id: String,
        /// The editor revision of the text sent, echoed from `Effect::AnswerQuestion`.
        revision: u64,
        result: Result<SubmitResponse, String>,
    },
    /// The answer to a secret request (or a secret given later) came back.
    SecretAnswered {
        generation: Generation,
        call_id: String,
        name: String,
        result: Result<withnav_client_api::secrets::SecretAccepted, String>,
    },
    /// `/secrets`: what the conversation sees.
    SecretsListed {
        generation: Generation,
        result: Result<withnav_client_api::secrets::SecretsBody, String>,
    },
    /// `/secrets revoke NAME` came back: whether there was one.
    SecretRevoked {
        generation: Generation,
        name: String,
        result: Result<bool, String>,
    },
    /// The server's command list.
    Commands {
        generation: Generation,
        result: Result<CommandsBody, String>,
    },
    /// A command request came back; `revision` is the editor revision it was typed at, if typed;
    /// `token` is the one its `Effect::RunCommand` carried.
    CommandRan {
        generation: Generation,
        name: String,
        revision: Option<u64>,
        token: u64,
        result: Result<CommandResponse, String>,
    },
    Stopped {
        generation: Generation,
        result: Result<StopResponse, String>,
    },
    ChildControlled {
        generation: Generation,
        child_session_id: String,
        control: ChildControl,
        result: Result<(), String>,
        pause_token: Option<withnav_client_api::event::PauseToken>,
    },
    DeliveryUncertain {
        generation: Generation,
    },
    ProtocolError {
        generation: Generation,
        message: String,
    },
    /// The workspace's git state was read; `None` when it is not a repository.
    Git {
        generation: Generation,
        status: Option<crate::git::GitStatus>,
    },
    /// Saving the user settings failed; the change still applies until the client quits.
    SettingsNotSaved {
        generation: Generation,
        message: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    NextTurn,
    Steer,
    Interrupt,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    ToggleBypass,
    OpenConfig,
    Config(super::config::ConfigAction),
    PickAgent(String),
    Submit(String),
    OpenOverlay(Overlay),
    CloseOverlay,
    Select(usize),
    NewConversation,
    ResumeSession(String),
    RequestDeleteSession(String),
    ConfirmDeleteSession,
    CancelDeleteSession,
    SessionDeleted {
        session_id: String,
        result: Result<bool, String>,
    },
    OpenChild(String),
    ContinueChild,
    ConfirmChildControl,
    CancelChildControl,
    PickModel(String),
    /// Moves the active conversation to `model_id` (`/model <model_id>`); on a tab with no
    /// conversation yet, the conversation will start on it.
    SwitchModel(String),
    Stop,
    Quit,
    Scroll(i32),
    ToggleBlock(String),
    SetMode(Mode),
    /// Draws with this theme while the picker is open, without saving it.
    PreviewTheme(crate::theme::ThemeId),
    /// Keeps this theme and saves it in the settings.
    PickTheme(crate::theme::ThemeId),
    /// Saves the favorite models (already updated in the UI state) in the settings.
    SaveFavoriteModels(Vec<String>),
    /// Submit with the editor revision the text was read at; `Submit(t)` is `SubmitAt { t, 0 }`.
    SubmitAt {
        text: String,
        revision: u64,
    },
    /// Runs a server command in the active conversation; `revision` is the editor revision when
    /// it was typed, so the editor is cleared once the server took it.
    RunCommand {
        name: String,
        arguments: String,
        revision: Option<u64>,
    },
    /// A row of the variant list: a variant name, or `off` for none. What it applies to is the
    /// list's `UiState::variant_pick`.
    PickVariant(String),
    /// Answers the open permission request of the active tab. The decision `hold` is "Hold for
    /// me": it stops the parallel review and keeps the request open.
    AnswerPermission {
        request_id: String,
        answer: PermissionAnswer,
    },
    QuestionMove(i32),
    QuestionToggle,
    QuestionDismiss,
    QuestionCustom,
    AnswerQuestion {
        answer: withnav_client_api::tools::AskAnswer,
        /// The editor revision of the text sent, so the editor is cleared only once accepted.
        revision: u64,
    },
    /// Opens the secret prompt on the newest secret request of the conversation.
    OpenSecret,
    /// Sends the value typed in the secret prompt (the reducer takes it from the prompt).
    SubmitSecret,
    /// Declines the secret request of the prompt.
    DeclineSecret,
    /// `/secrets`: lists the conversation's secrets.
    ListSecrets,
    /// `/secrets revoke NAME`.
    RevokeSecret(String),
    /// `/attach <path>`: checks the file and, if it can be sent, adds a chip to the message box.
    Attach(String),
    /// `/attach clear`: drops the chips of the message box.
    ClearAttachments,
    /// `/paste-image`: attaches the image on the local clipboard, like `/attach`.
    PasteImage,
    /// `/image [n]`: opens the nth image of the transcript (the last by default) in the system
    /// viewer.
    OpenImage(String),
    /// Shows a notice in the active conversation; nothing else happens.
    ShowNotice(String),
    /// Switches the active conversation between the build and plan agents.
    ToggleAgent,
    /// Shows the tab at this index (0 is the first).
    SwitchTab(usize),
    /// Closes the active tab; its conversation stays on the server.
    CloseTab,
    /// Hides or shows the tab sidebar.
    ToggleSidebar,
    /// Hides or shows the right column.
    TogglePanel,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Agents,
    Skills,
    Models,
    Sessions,
    Commands,
    Help,
    Themes,
    /// The variants of a model: the second step of the model picker, or `/variant`.
    Variants,
    Children,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildControl {
    Stop,
    Continue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    AnswerQuestion {
        session_id: String,
        answer: withnav_client_api::tools::AskAnswer,
        revision: u64,
    },
    /// Carries the value to the secrets endpoint; its `Debug` never prints it.
    SubmitSecret {
        session_id: String,
        call_id: String,
        /// The requested secret's name, for the failure notice: the submission carries one only
        /// when the value is given later.
        name: String,
        submission: withnav_client_api::secrets::SecretSubmission,
    },
    ListSecrets(String),
    RevokeSecret {
        session_id: String,
        name: String,
    },
    SetBypass {
        session_id: String,
        enabled: bool,
    },
    FetchConfig(u64),
    WriteConfig(super::config::WriteRequest),
    TestGateway(String),
    ApplyConfigTheme(crate::theme::ThemeId),
    LeaveConfig,
    FetchAgents(Option<String>),
    FetchLayers,
    /// Reads `GET /v1/mcp`: at start, and on every stream (re)connection, since the
    /// `mcp.status` event is live-only.
    FetchMcp,
    FetchSkills(String),
    WatchChild {
        parent_session_id: String,
        tab_id: u64,
        generation: Generation,
        child_session_id: String,
    },
    UnwatchChild(String),
    FetchModels,
    ListSessions,
    DeleteSession(String),
    /// Reads the server's command list.
    FetchCommands,
    /// Sends a decision on a permission request; the outcome comes back as
    /// `ClientEvent::PermissionAnswered`. `binding` is the digest and turn of the request the
    /// Captain saw: an answer for another call is refused as stale.
    AnswerPermission {
        session_id: String,
        request_id: String,
        answer: PermissionAnswer,
        binding: Option<PermissionBinding>,
    },
    /// Runs a command in a session; the outcome comes back as `ClientEvent::CommandRan`, with
    /// the same `token` (the tab's own number for the request, so an answer finds its request).
    RunCommand {
        session_id: String,
        request: CommandRequest,
        revision: Option<u64>,
        token: u64,
    },
    Create(CreateSessionRequest),
    Resume(String),
    FetchMetadata(String),
    /// Briefly retry the persisted outcome after a child's terminal stream event.
    FetchChildTerminalMetadata(String),
    /// Reads the session's context snapshot; `epoch` is echoed in `ClientEvent::Context`.
    FetchContext {
        session_id: String,
        epoch: u64,
    },
    /// Reads the session ledger; the answer comes back as `ClientEvent::Ledger`.
    FetchLedger(String),
    /// Reads the memory items the session may be given; the answer comes back as
    /// `ClientEvent::Memory`.
    FetchMemory(String),
    Subscribe {
        session_id: String,
        cursor: Option<u64>,
    },
    Unsubscribe,
    Send(SubmitRequest),
    Stop(String),
    ControlChild {
        parent_session_id: String,
        child_session_id: String,
        control: ChildControl,
        pause_token: Option<withnav_client_api::event::PauseToken>,
    },
    Quit,
    /// Writes the theme id to the user settings.
    SaveTheme(crate::theme::ThemeId),
    /// Writes the favorite model names to the user settings.
    SaveFavoriteModels(Vec<String>),
    /// Reads the workspace's git state in the background; it comes back as `ClientEvent::Git`.
    ReadGit,
    /// Clears the editor if it still holds the text sent at `revision`.
    ClearEditor {
        revision: u64,
    },
    /// Send `request`; the runtime echoes `revision` in `ClientEvent::Submitted` so the editor is
    /// only cleared if it was not edited since. Replaces `Send`, which the reducer no longer emits.
    SendAt {
        request: SubmitRequest,
        revision: u64,
    },
    /// Like `SendAt`, for a message with images: the runtime uploads each file to the session
    /// first (which only exists by now), appends the returned references to `request.content`
    /// after the text, and sends. An attachment already `uploaded` to this session is named, not
    /// uploaded again. A failure comes back as a failed `Submitted` (or `DeliveryUncertain`),
    /// preceded by `ClientEvent::AttachmentsUploaded` when images were stored meanwhile.
    SendWithAttachments {
        request: SubmitRequest,
        revision: u64,
        attachments: Vec<crate::state::PendingAttachment>,
        /// The tab's `attachments_send` for this message, echoed in `AttachmentsUploaded`.
        send: u64,
    },
    /// Looks at the file named by `/attach` (`path` as typed: `~` and relative paths are
    /// resolved by the runtime) and reports `ClientEvent::AttachmentChecked`.
    CheckAttachment {
        path: String,
        /// Echoed in `ClientEvent::AttachmentChecked`.
        revision: u64,
    },
    /// Saves the image on the local clipboard to a private file and reports
    /// `ClientEvent::AttachmentChecked`.
    PasteImage {
        /// Echoed in `ClientEvent::AttachmentChecked`.
        revision: u64,
    },
    /// Downloads one stored image and opens it in the system viewer; reports
    /// `ClientEvent::ImageOpened`.
    OpenImage {
        session_id: String,
        number: usize,
        image: withnav_client_api::attachment::ImageRef,
    },
    /// Opens the variant list of the active conversation, from the offer the server just gave.
    ShowVariants {
        /// The variant in use according to that same answer; the list starts on it.
        current: Option<String>,
    },
    /// Puts the draft of the tab that came forward in the editor, at the revision it was kept at,
    /// so a send still in flight from that tab can clear it.
    SetEditor {
        text: String,
        revision: u64,
    },
}
pub use withnav_client_state::ProtocolError;
