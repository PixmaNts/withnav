//! Administration bodies: providers, models, assignments and their credentials, as the owner's web
//! app reads and writes them.
//!
//! Nothing here ever carries a secret. A provider is shown with `credential` (`stored`,
//! `environment` or `missing`) and the environment variable it may fall back to; the key itself is
//! accepted once by [`AdminKeyRequest`] and never returned by any body.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// What one connection's credential resolves to, never the credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialState {
    /// A key is stored in the home's private `auth.json`.
    Stored,
    /// No stored key, but the named environment variable is set.
    Environment,
    /// Neither: calls through this connection would be refused.
    Missing,
}

impl CredentialState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Environment => "environment",
            Self::Missing => "missing",
        }
    }
}

/// One connection as the administration screen shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminProvider {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// The header names this connection adds; never the values.
    pub header_names: Vec<String>,
    pub connect_timeout_ms: u64,
    pub request_timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_format: Option<String>,
    /// Whether this connection fronts other vendors' models under its own aliases (stated by the
    /// owner, or implied by an OmniRoute catalogue format): its capabilities are never guessed.
    #[serde(default)]
    pub proxy: bool,
    pub enabled: bool,
    /// `stored`, `environment` or `missing`.
    pub credential: String,
    /// How many enabled models go through this connection.
    pub models: u64,
}

/// One model alias as the administration screen shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminModel {
    #[serde(default)]
    pub capability_sources: std::collections::BTreeMap<String, String>,
    /// The alias the runtime resolves (`gateway/upstream-id`).
    pub alias: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `chat`, `fim` or `systemone`.
    pub api: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_message_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    pub supports_tools: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_parallel_tool_calls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    /// The provider's own thinking flag, passed through untouched: the screen does not edit it, and a
    /// save must not drop what the file stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    /// `preserve` or `omit`, as the runtime reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_history: Option<String>,
    /// The effort variants this alias declares, verbatim: the screen shows their names and sends
    /// them back unchanged, so a save never drops a body the form does not edit.
    pub variants: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
    pub enabled: bool,
    /// Whether the connection it names is enabled.
    pub provider_enabled: bool,
    /// The roles and layers that currently run on it.
    pub used_by: Vec<String>,
}

/// One role's assignment, as shown.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdminAssignment {
    pub role: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

/// The whole administration state: what the screen reads in one request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminState {
    /// The settings revision every write must name.
    pub revision: u64,
    pub providers: Vec<AdminProvider>,
    pub models: Vec<AdminModel>,
    #[serde(default)]
    pub gone_models: Vec<GoneModel>,
    /// `agents.<role>` assignments.
    pub agents: Vec<AdminAssignment>,
    /// `layers.<layer>` assignments, the decision model among them.
    pub layers: Vec<AdminAssignment>,
    pub default_agent: String,
    /// Absent until the document has been written once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_change: Option<AdminChange>,
    /// Whether the materialised files still match the stored document. `false` means someone
    /// edited `models.json` or `config.json` by hand, and the next write overwrites that edit.
    pub files_in_sync: bool,
    /// The model a new workflow version's `decide` step runs on when it names none; absent means
    /// [`AdminState::workflow_decision_default`]. Independent of the permission layer `instinct`.
    #[serde(default)]
    pub workflow_decision: Option<String>,
    /// The built-in decision model used while `workflow_decision` is unset.
    #[serde(default)]
    pub workflow_decision_default: String,
    /// Why the runtime files of a home that holds no document yet could not be imported. Those
    /// files are left as they are, and a catalogue save replacing them needs `confirm_import`.
    #[serde(default)]
    pub import_problem: Option<String>,
}

/// A declared model missing from the last successful discovery, with its consumers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoneModel {
    pub alias: String,
    pub provider: String,
    pub model: String,
    pub used_by: Vec<String>,
}

/// The last accepted administrative write.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdminChange {
    pub revision: u64,
    pub at: String,
    pub actor: String,
}

/// What a discovery run found on one connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminDiscovery {
    pub provider: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The model ids the connection announces, sorted, each with what it says about them.
    pub models: Vec<AdminDiscoveredModel>,
    #[serde(default)]
    pub new: Vec<String>,
    #[serde(default)]
    pub gone: Vec<String>,
    #[serde(default)]
    pub fetched_at: Option<String>,
}

/// One model a connection announces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminDiscoveredModel {
    pub id: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// What a proxy states instead: one alias may reach several models, so the owner confirms it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    pub supports_tools: bool,
    /// The effort tiers the connection reports for this model, when it reports any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort_tiers: Vec<String>,
    /// Whether the catalogue already declares this alias for this connection.
    pub declared: bool,
}

/// Why a decision test did not get the known answer. The provider's own words are never carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionTestReason {
    UnknownAlias,
    NotDecisionModel,
    /// The model or its connection is switched off.
    Disabled,
    NoKey,
    Timeout,
    /// The answer does not have the form of a decision.
    InvalidAnswer,
    /// A well-formed answer that is not the known one, `unsure` included.
    WrongAnswer,
    ProviderUnavailable,
}

/// The result of asking one saved decision model the fixed test question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminDecisionTest {
    pub alias: String,
    pub ok: bool,
    /// Milliseconds the call took; `0` when nothing was sent.
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<DecisionTestReason>,
}

/// The result of testing one connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminConnectionTest {
    pub provider: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why it failed: `no_key`, `unusable`, `unreachable`, `timeout`, `status` (then `status` is
    /// the server's), `not_a_list` or `too_large`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Milliseconds from the request to the first complete answer.
    pub elapsed_ms: u64,
}

/// A write of the catalogue document: the whole document, as canonical as the screen made it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminCatalogueRequest {
    /// The settings revision the caller read; a different one is a conflict, never a merge.
    pub revision: u64,
    pub catalogue: Value,
    /// Confirms that a connection whose key is stored may now point at another base URL. Without
    /// it, such a change is refused: a stored secret is never redirected by an edit alone.
    #[serde(default)]
    pub confirm_redirect: bool,
    /// Confirms that the runtime files a home could not import (`AdminState::import_problem`) may
    /// be replaced by this document. Without it such a save is refused, so a configuration the
    /// screen could not read is never overwritten by an edit made without seeing it.
    #[serde(default)]
    pub confirm_import: bool,
}

/// A write of the assignments document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminAssignmentsRequest {
    pub revision: u64,
    pub assignments: Value,
}

/// Storing one connection's key once. `api_key` is never echoed back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminKeyRequest {
    pub api_key: String,
}

/// One named secret as the owner's screen lists it: never its value.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdminSecret {
    pub name: String,
    pub set_at: String,
}

/// The owner's named secrets, never their values.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdminSecrets {
    pub items: Vec<AdminSecret>,
    /// `unlocked`, `locked:key_missing` or `locked:key_wrong`.
    pub state: String,
}

/// Storing one named secret's value once; the value is never echoed back or returned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminSecretRequest {
    pub value: String,
}

/// The Telegram settings as the owner's screen reads and writes them: never the bot token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTelegramSettings {
    pub quiet_start: String,
    pub quiet_end: String,
    pub notify_enabled: bool,
    pub max_per_hour: u32,
    pub web_url: Option<String>,
    pub digest_at: Option<String>,
}

/// Where the bot token the next start would use comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TelegramTokenSource {
    /// The systemd credential `telegram-bot-token`.
    Credential,
    /// The variable `BOSCO_TELEGRAM_BOT_TOKEN`.
    Environment,
    /// The named secret `telegram_bot_token`.
    Secret,
    None,
}

/// The bot token's place, never the token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminTelegramToken {
    pub source: TelegramTokenSource,
    /// Whether a token typed on the page would be the one used.
    pub editable: bool,
    /// Whether the vault holds a token, used or not.
    pub stored: bool,
    /// The vault's state, as `AdminSecrets::state`.
    pub vault: String,
    /// Why the credential cannot be read.
    pub problem: Option<String>,
}

/// One forum topic and the persona it talks to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTelegramTopic {
    pub topic: i64,
    pub persona: String,
}

/// The owner's forum supergroup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTelegramForum {
    pub chat_id: i64,
    pub topics: Vec<AdminTelegramTopic>,
}

/// The Telegram channel's setup: `config/telegram.json`'s places and the token's source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminTelegramState {
    pub revision: String,
    /// Whether `config/telegram.json` exists.
    pub configured: bool,
    /// Why the file on disk is refused; it is then not rewritten from the page.
    pub problem: Option<String>,
    pub enabled: bool,
    pub owner_user_id: Option<i64>,
    pub chat_id: Option<i64>,
    pub forum: Option<AdminTelegramForum>,
    pub token: AdminTelegramToken,
    /// Whether this process started the channel.
    pub channel_running: bool,
    /// Whether the file or the token changed since this process started.
    pub restart_needed: bool,
    /// Why the channel did not start, when it should have; never holding a secret.
    pub start_problem: Option<String>,
    /// The personas a forum topic can talk to.
    pub personas: Vec<String>,
}

/// A write of the channel's places at the revision read.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTelegramChannelWrite {
    pub revision: String,
    pub enabled: bool,
    pub owner_user_id: i64,
    pub chat_id: Option<i64>,
    pub forum: Option<AdminTelegramForum>,
}

/// Storing the bot token once; it is never echoed back or returned.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTelegramTokenRequest {
    pub token: String,
}

/// Why a probe of the Bot API gave nothing. Telegram's own words are never carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TelegramProbeFailure {
    NoToken,
    TokenUnreadable,
    Unauthorized,
    /// Another reader or a webhook already takes the bot's updates.
    Conflict,
    RateLimited,
    Unreachable,
    Refused,
}

/// The connection test: the bot the token belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminTelegramBot {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<TelegramProbeFailure>,
}

/// Someone who wrote to the bot, where. Never the text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminTelegramCandidate {
    pub user_id: i64,
    pub name: String,
    pub username: Option<String>,
    pub chat_id: i64,
    /// `private` or `supergroup`.
    pub chat_type: String,
    pub chat_title: Option<String>,
    pub topic: Option<i64>,
    /// Whether this private chat sent exactly the code the page asked for.
    pub sent_code: bool,
}

/// A detection, with the code the page asked the owner to send, if any.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTelegramDetectRequest {
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminTelegramCandidates {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<TelegramProbeFailure>,
    pub candidates: Vec<AdminTelegramCandidate>,
}

/// The automatic-task bounds as the screen reads and writes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminAutoTaskSettings {
    pub per_persona: u64,
    pub total: u64,
    pub per_hour: u64,
}

/// One zone a schedule or the owner may be in, with its offset from UTC now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminZone {
    pub name: String,
    pub offset_minutes: i32,
}

/// An active workflow whose schedule is written in another zone than the owner's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminZoneWorkflow {
    pub id: String,
    pub timezone: String,
}

/// The owner's time zone, the zones he may choose and the schedules that keep another one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminTimeZone {
    pub revision: String,
    pub timezone: String,
    pub zones: Vec<AdminZone>,
    pub differing: Vec<AdminZoneWorkflow>,
}

/// A time zone write at the revision read; it applies at once.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTimeZoneWrite {
    pub revision: String,
    pub timezone: String,
}

/// The two switches of the owner's memory at the revision read; they apply at once.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminMemoryWrite {
    pub revision: String,
    /// Read a conversation once it is over and keep what it teaches about the owner.
    pub learn: bool,
    /// Tell the new conversations what is known of the owner.
    pub read: bool,
}

/// The public address and the trusted proxies, as saved and as the running host uses them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminPublicAccess {
    pub revision: String,
    pub public_origin: Option<String>,
    pub trusted_proxies: Vec<String>,
    /// Why the saved values cannot be used, after a hand edit; they then read as absent.
    pub problem: Option<String>,
    pub running: AdminPublicAccessValues,
    /// The settings the command line gives, which wins over the saved ones: `public_origin`,
    /// `trusted_proxies`.
    pub from_command: Vec<String>,
    /// The address the host listens on.
    pub listen: String,
    /// The origins the page may be open at without a public address.
    pub direct_origins: Vec<String>,
    /// The next start would use other values than the running host.
    pub restart_needed: bool,
    pub applies: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminPublicAccessValues {
    pub public_origin: Option<String>,
    pub trusted_proxies: Vec<String>,
}

/// A write of both settings at the revision read; `null` and an empty list remove them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminPublicAccessWrite {
    pub revision: String,
    pub public_origin: Option<String>,
    pub trusted_proxies: Vec<String>,
}

/// The settings state: its file revision, the two sections and when a save applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminSettingsState {
    pub revision: String,
    pub telegram: Option<AdminTelegramSettings>,
    pub auto_tasks: AdminAutoTaskSettings,
    pub applies: String,
}

/// A settings write: the revision read and both sections. The Telegram part is `null` until
/// `config/telegram.json` exists. `applies` may be sent back when the document read from
/// [`AdminSettingsState`] is written as is; it is ignored since a save always applies at the
/// next start.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminSettingsWrite {
    pub revision: String,
    pub telegram: Option<AdminTelegramSettings>,
    pub auto_tasks: AdminAutoTaskSettings,
    #[serde(default)]
    pub applies: Option<String>,
}

/// The conversation settings of `config.json` the assistant's sessions read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminConversationValues {
    /// `permissions.review`: `off`, `shadow` or `on`.
    pub review: String,
    /// `compaction.writer`: `metacognition` or `session`.
    pub compaction_writer: String,
    /// `compaction.chunk_tokens`, at least 1.
    pub chunk_tokens: u64,
}

/// `GET /api/v1/admin/conversations`: the values in effect, their defaults and which of them the
/// file sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminConversationSettings {
    pub revision: String,
    #[serde(flatten)]
    pub values: AdminConversationValues,
    pub defaults: AdminConversationValues,
    /// The lowest `chunk_tokens` this route accepts; a file may hold a lower one.
    pub chunk_tokens_min: u64,
    /// The names of the values the file sets; the others are at their default.
    pub set: Vec<String>,
    /// A value of the file the harness refuses, at its field.
    pub problems: Vec<crate::web::Diagnostic>,
    /// Whether a model is assigned to the metacognition layer, which the review and the
    /// `metacognition` summary writer call.
    pub metacognition_assigned: bool,
    pub applies: String,
}

/// `PUT /api/v1/admin/conversations`: all three settings at the revision read; `null` removes the
/// key, which returns it to its default.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminConversationWrite {
    pub revision: String,
    pub review: Option<String>,
    pub compaction_writer: Option<String>,
    pub chunk_tokens: Option<u64>,
    /// Required when the review changes to `off` or to `on`.
    #[serde(default)]
    pub confirm_review: bool,
}

/// Something a backup does not copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotIncluded {
    /// `persona_root` (a persona's folder outside `persona_roots`), `link` (a symbolic link) or
    /// `definition` (a persona definition that could not be read, so its folder is unknown).
    pub kind: String,
    pub path: String,
}

/// `GET /api/v1/admin/backups`: where the page's backups are, and each of them.
#[derive(Clone, Debug, Serialize)]
pub struct AdminBackups {
    pub directory: String,
    /// Where the vault key is looked for; no backup carries it.
    pub vault_key_file: Option<String>,
    /// The systemd credential giving the vault key, instead of a file.
    pub vault_key_credential: Option<String>,
    /// What a backup written now would leave out.
    pub not_included: Vec<NotIncluded>,
    pub backups: Vec<AdminBackup>,
    /// The nightly backups; absent while `bosco.json` cannot be read.
    pub automatic: Option<AdminAutomaticBackups>,
}

/// The automatic backups: their settings and what the last attempts came to. Instants are
/// RFC 3339 in UTC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminAutomaticBackups {
    /// The revision of `bosco.json` a write must name.
    pub revision: String,
    pub enabled: bool,
    /// `HH:MM` in the owner's time zone.
    pub at: String,
    /// How many automatic backups are kept.
    pub keep: u8,
    pub running: bool,
    /// The next attempt, absent while they are off.
    pub next: Option<String>,
    pub last_success: Option<String>,
    /// The last failure, kept after a later success.
    pub last_failure: Option<AdminBackupFailure>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdminBackupFailure {
    pub at: String,
    /// `insufficient_space`, `backup_location`, `interrupted` (the host stopped meanwhile) or
    /// `failed`.
    pub reason: String,
    pub message: String,
}

/// `PUT /api/v1/admin/backups`: the settings of the automatic backups, applied without a restart.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminAutomaticBackupsWrite {
    pub revision: String,
    pub enabled: bool,
    pub at: String,
    pub keep: u64,
}

/// One backup of the page's folder.
#[derive(Clone, Debug, Serialize)]
pub struct AdminBackup {
    pub name: String,
    /// Written by the host at night, and deleted by it once enough newer ones exist.
    pub automatic: bool,
    pub created_at: Option<String>,
    pub size_bytes: u64,
    /// False for a backup cut off before its manifest: it cannot be restored.
    pub complete: bool,
    pub restore_command: String,
    /// What this backup left out, from its manifest.
    pub not_included: Vec<NotIncluded>,
}

/// `GET /api/v1/admin/devices`: the paired browsers, the caller's first, and the pairing links
/// not used yet.
#[derive(Clone, Debug, Serialize)]
pub struct AdminDevices {
    pub devices: Vec<AdminDevice>,
    pub pending_links: Vec<PendingLink>,
}

/// One paired browser. `id` is made for this list: neither the cookie's secret nor what is
/// stored of it.
#[derive(Clone, Debug, Serialize)]
pub struct AdminDevice {
    pub id: String,
    /// Made from the browser's own description; `null` when unknown.
    pub name: Option<String>,
    pub paired_at: String,
    /// To about five minutes; `null` when never recorded.
    pub last_used_at: Option<String>,
    pub expires_at: String,
    pub current: bool,
    /// `terminal_link`, `browser_link` or `password`; `null` for a session opened by a release that
    /// did not keep it.
    pub opened_with: Option<String>,
    /// The IP address the browser was opened from and the one last seen, the latter written with
    /// `last_used_at`; `null` for a session opened by a release that did not keep them.
    pub opened_from: Option<String>,
    pub last_from: Option<String>,
}

/// A pairing link not used yet; its code is only in the answer that minted it.
#[derive(Clone, Debug, Serialize)]
pub struct PendingLink {
    pub id: String,
    pub expires_in_seconds: i64,
}

/// `POST /api/v1/admin/devices/links`: the one answer holding the code, which gives full access
/// to whoever uses it first. No `Debug`, so that it cannot be logged by accident.
#[derive(Clone, Serialize)]
pub struct PairingLink {
    pub id: String,
    pub code: String,
    pub expires_in_seconds: i64,
}

/// `GET /api/v1/admin/sign-in`: the ways to sign in that the owner turns on, one field each.
#[derive(Clone, Debug, Serialize)]
pub struct AdminSignIn {
    pub password: AdminPassword,
    pub oidc: AdminOidc,
}

/// The state of the OpenID Connect provider: never its secret, nor the identity linked.
#[derive(Clone, Debug, Serialize)]
pub struct AdminOidc {
    pub configured: bool,
    /// The owner's identity is known: the way in exists, unless `problem` says why not.
    pub linked: bool,
    pub issuer: Option<String>,
    pub client_id: Option<String>,
    pub name: Option<String>,
    /// `vault_locked`, `vault_error` or `secret_missing`.
    pub problem: Option<String>,
    /// As [`AdminPassword::allowed_here`].
    pub allowed_here: bool,
    /// The callback address to register at the provider; `null` when the host has no address where
    /// this way may be used.
    pub callback: Option<String>,
}

/// `PUT /api/v1/admin/sign-in/oidc` body. No `Debug`, so that it cannot be logged by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcSettings {
    pub issuer: String,
    pub client_id: String,
    /// Absent to keep the known one, for the same address and client only.
    pub client_secret: Option<String>,
    pub name: Option<String>,
    pub current_password: Option<String>,
}

/// `POST /api/v1/admin/sign-in/oidc/check` body.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcCheck {
    pub issuer: String,
}

/// What is wrong with a provider's address, `null` for nothing.
#[derive(Clone, Debug, Serialize)]
pub struct OidcChecked {
    /// `address`, `plain_http`, `unreachable`, `certificate`, `not_a_provider` or `issuer_differs`.
    pub problem: Option<String>,
    /// Technical, in English.
    pub detail: Option<String>,
}

/// The body of `POST /api/v1/admin/sign-in/oidc/link` and `/off`. No `Debug`, as above.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcProof {
    pub current_password: Option<String>,
}

/// `POST /api/v1/admin/sign-in/oidc/off`.
#[derive(Clone, Debug, Serialize)]
pub struct OidcOff {
    /// The client's secret could not be erased from the vault, which is locked.
    pub secret_left: bool,
}

/// The state of the password, without the e-mail.
#[derive(Clone, Debug, Serialize)]
pub struct AdminPassword {
    pub on: bool,
    /// `false` where this request came to another address than the host's own, or to one where a
    /// password would travel in clear: it can then be neither set nor used from there.
    pub allowed_here: bool,
    /// Changing it or turning it off asks this browser for the current one.
    pub current_password_needed: bool,
    /// Seconds during which this browser, opened by a link of the command line, may still replace
    /// the password once without the current one; `null` without that right or that password.
    pub replace_seconds_left: Option<i64>,
}

/// `PUT /api/v1/admin/sign-in/password` body. No `Debug`, so that it cannot be logged by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordSet {
    /// Needed the first time; absent afterwards to keep the same.
    pub email: Option<String>,
    pub password: String,
    pub current_password: Option<String>,
}

/// `POST /api/v1/admin/sign-in/password/off` body. No `Debug`, as above.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordOff {
    pub current_password: Option<String>,
}

/// What was removed: by `POST /api/v1/admin/devices/disconnect-others`, or by a changed password.
#[derive(Clone, Debug, Serialize)]
pub struct DevicesDisconnected {
    pub disconnected: usize,
    pub links_cancelled: usize,
}

/// How long the detail of finished runs is kept, and what the last purge did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminRetention {
    /// The revision a write must name; 0 while the setting was never saved.
    pub revision: u64,
    pub enabled: bool,
    /// The detail of a run is erased once it finished more than this many days ago.
    pub days: u64,
    /// The last completed purge, absent before the first one.
    pub last_purge: Option<AdminRetentionPurge>,
    /// How many runs have had their detail erased since the home exists.
    pub erased_runs: u64,
    /// Present while nothing is erased because the machine's date cannot be believed.
    pub suspended: Option<AdminRetentionSuspension>,
}

/// Why the purge is suspended, as RFC 3339 instants in UTC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminRetentionSuspension {
    /// The date the machine gave when the purge was suspended.
    pub since: String,
    /// The last date known to be right.
    pub trusted_at: String,
    /// The machine's date now: what the owner confirms.
    pub clock_at: String,
}

/// The owner's confirmation that the machine's date is right.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminClockConfirmation {
    /// `suspended.clock_at` as the owner saw it.
    pub clock_at: String,
}

/// One completed purge: when it ended (RFC 3339, UTC) and how many runs it erased.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminRetentionPurge {
    pub at: String,
    pub runs: u64,
}

/// A write of the retention setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminRetentionWrite {
    pub revision: u64,
    pub enabled: bool,
    pub days: u64,
    /// How many runs the owner agreed to erase at once, when the setting erases sooner than
    /// before; the write is refused with the number when it would erase more.
    #[serde(default)]
    pub confirmed_runs: u64,
}

/// The outcome of a key write: the new state, never the key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminKeyStored {
    pub provider: String,
    pub credential: String,
    /// True when the key was written where a previous one was replaced.
    pub replaced: bool,
}

/// What one model is used by, before it is removed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminModelUsage {
    pub alias: String,
    /// `agents.<role>` and `layers.<layer>` entries that name it.
    pub roles: Vec<String>,
    /// Personas whose definition names it.
    pub personas: Vec<String>,
    /// Enabled workflows whose approved version names it as a decision model or an agent model.
    pub workflows: Vec<String>,
    /// The conversations currently pinned to it.
    pub conversations: u64,
}

/// A read-only replacement plan, including consumers that must stay pinned.
#[derive(Serialize)]
pub struct ReplacementPreview {
    #[serde(flatten)]
    pub usage: AdminModelUsage,
    pub not_changed: Vec<ReplacementExclusion>,
}

/// An approved workflow that a replacement leaves untouched.
#[derive(Serialize)]
pub struct ReplacementExclusion {
    pub workflow: String,
    pub reason: &'static str,
}

/// A refused administration write: one diagnostic per problem, at its pointer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminRefused {
    pub diagnostics: Vec<crate::web::Diagnostic>,
}
