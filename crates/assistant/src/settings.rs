//! The owner's settings kept in `config/telegram.json` and `config/bosco.json`: read them for
//! the Administration screen and write them atomically, preserving the fields the screen does not
//! edit. Both files are plain JSON and stay hand-editable; the revision is the SHA-256 of their
//! bytes, so a hand edit or another save is seen as a stale form.

use std::path::Path;

use assistant_api::admin::{
    AdminAutoTaskSettings, AdminAutomaticBackupsWrite, AdminConversationSettings,
    AdminConversationValues, AdminConversationWrite, AdminMemoryWrite, AdminPublicAccessWrite,
    AdminSettingsState, AdminSettingsWrite, AdminTelegramSettings, AdminTimeZoneWrite,
};
use assistant_api::web::Diagnostic;
use assistant_core::time::zone::{DEFAULT_ZONE, named_zone};
use sha2::{Digest, Sha256};
use withnav_harness::settings::{ReviewMode, Settings, SettingsError};

use crate::dirs::{AutoTaskSettings, SETTINGS_FILE, parse_auto_tasks};
use crate::public_access::{Network, PublicAccess, parse_origin};
use crate::telegram::{self, CONFIG_FILE};

/// The settings are read by the Telegram channel and the automatic-task loop at start: a save
/// applies at the next start.
pub const APPLIES_RESTART: &str = "restart";

/// The `bosco.json` key that turns authentication off. Written by hand only: no route of the
/// page reads or changes it.
pub(crate) const AUTHENTICATION: &str = "authentication";

/// The one value of [`AUTHENTICATION`]: it says what it does, so that nobody sets it by mistake.
pub(crate) const AUTHENTICATION_OFF: &str = "off-anyone-can-take-control";

/// Whether an `authentication` value turns it off. Any other value is refused instead of guessed.
pub(crate) fn authentication_off(value: Option<&serde_json::Value>) -> Result<bool, String> {
    match value {
        None => Ok(false),
        Some(value) if value == AUTHENTICATION_OFF => Ok(true),
        Some(_) => Err(format!(
            "{AUTHENTICATION} must be left out, which keeps it on, or be \"{AUTHENTICATION_OFF}\", \
             which lets whoever reaches Bosco control it"
        )),
    }
}

/// Whether the file as it is now turns authentication off; `false` for one no host would start on.
pub(crate) fn read_authentication_off(config_dir: &Path) -> bool {
    read_optional(&config_dir.join(SETTINGS_FILE))
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|document| authentication_off(document.get(AUTHENTICATION)) == Ok(true))
}

/// The `bosco.json` key holding the owner's zone.
const TIMEZONE: &str = "timezone";

/// The owner's zone as `bosco.json` names it, the default one without the key, and the
/// file's revision.
pub fn read_time_zone(config_dir: &Path) -> Result<(&'static str, String), String> {
    let text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let zone = match &text {
        Some(text) => {
            let document: serde_json::Value = serde_json::from_str(text)
                .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?;
            time_zone_of(document.get(TIMEZONE))?
        }
        None => DEFAULT_ZONE,
    };
    let revision = revision_of(text.as_deref().map(str::as_bytes), None);
    Ok((zone, revision))
}

/// The zone a `timezone` value names, by the lookup schedules use.
pub(crate) fn time_zone_of(value: Option<&serde_json::Value>) -> Result<&'static str, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(DEFAULT_ZONE),
        Some(value) => value
            .as_str()
            .and_then(named_zone)
            .map(|(name, _)| name)
            .ok_or_else(|| format!("timezone must be an IANA name such as {DEFAULT_ZONE}, or UTC")),
    }
}

/// What one write of the time zone came to.
#[derive(Clone, Debug, PartialEq)]
pub enum TimeZoneWriteOutcome {
    Applied(&'static str),
    Stale { current: String },
    Refused(Vec<Diagnostic>),
}

/// Writes the owner's zone in `bosco.json` at the revision read; other keys are kept.
pub fn write_time_zone(
    config_dir: &Path,
    request: &AdminTimeZoneWrite,
) -> Result<TimeZoneWriteOutcome, String> {
    let Some((name, _)) = named_zone(&request.timezone) else {
        return Ok(TimeZoneWriteOutcome::Refused(vec![diagnostic(
            "/timezone",
            format!("timezone must be an IANA name such as {DEFAULT_ZONE}, or UTC"),
        )]));
    };
    if let Some(current) = write_key(
        config_dir,
        &request.revision,
        TIMEZONE,
        Some(serde_json::json!(name)),
    )? {
        return Ok(TimeZoneWriteOutcome::Stale { current });
    }
    Ok(TimeZoneWriteOutcome::Applied(name))
}

/// Writes `key` of `bosco.json`, or removes it, at the revision read; other keys are kept and
/// a file that would not change is not written. `Some(current)` when the file is at another
/// revision, nothing written.
fn write_key(
    config_dir: &Path,
    revision: &str,
    key: &str,
    value: Option<serde_json::Value>,
) -> Result<Option<String>, String> {
    let path = config_dir.join(SETTINGS_FILE);
    let old = read_optional(&path)?;
    let current = revision_of(old.as_deref().map(str::as_bytes), None);
    if revision != current {
        return Ok(Some(current));
    }
    let mut document: serde_json::Value = match &old {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?,
        None => serde_json::json!({}),
    };
    let Some(object) = document.as_object_mut() else {
        return Err(format!("{SETTINGS_FILE} is not a JSON object"));
    };
    if object.get(key) == value.as_ref() {
        return Ok(None);
    }
    match value {
        Some(value) => object.insert(key.to_owned(), value),
        None => object.remove(key),
    };
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("{SETTINGS_FILE}: cannot encode: {error}"))?;
    crate::dirs::create_private(config_dir).map_err(|error| error.to_string())?;
    write_private(&path, &bytes)?;
    Ok(None)
}

/// The `bosco.json` key holding the automatic backups' settings. A release that does not know
/// it refuses to start on it, so it is there only while a value differs from its default.
const BACKUPS: &str = "backups";
/// The most automatic backups the owner may keep.
const BACKUPS_KEEP_MAX: u8 = 30;

/// When the automatic backups are written and how many are kept.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackupSettings {
    pub enabled: bool,
    /// `HH:MM` in the owner's time zone.
    pub at: String,
    pub keep: u8,
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            at: "03:00".to_owned(),
            keep: 7,
        }
    }
}

/// The settings a `backups` value holds, each absent field at its default.
pub(crate) fn backups_of(value: Option<&serde_json::Value>) -> Result<BackupSettings, String> {
    let Some(value) = value else {
        return Ok(BackupSettings::default());
    };
    let settings: BackupSettings =
        serde_json::from_value(value.clone()).map_err(|error| format!("backups: {error}"))?;
    telegram::check_hh_mm("backups.at", &settings.at)?;
    if !(1..=BACKUPS_KEEP_MAX).contains(&settings.keep) {
        return Err(format!(
            "backups.keep must be an integer from 1 to {BACKUPS_KEEP_MAX}"
        ));
    }
    Ok(settings)
}

/// The automatic backups' settings as `bosco.json` holds them now, and the file's revision.
pub fn read_backups(config_dir: &Path) -> Result<(BackupSettings, String), String> {
    let text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let settings = match &text {
        Some(text) => {
            let document: serde_json::Value = serde_json::from_str(text)
                .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?;
            backups_of(document.get(BACKUPS))?
        }
        None => BackupSettings::default(),
    };
    let revision = revision_of(text.as_deref().map(str::as_bytes), None);
    Ok((settings, revision))
}

/// What one write of the automatic backups' settings came to.
#[derive(Clone, Debug, PartialEq)]
pub enum BackupsWriteOutcome {
    Applied,
    Stale { current: String },
    Refused(Vec<Diagnostic>),
}

/// Writes the automatic backups' settings in `bosco.json` at the revision read.
pub fn write_backups(
    config_dir: &Path,
    request: &AdminAutomaticBackupsWrite,
) -> Result<BackupsWriteOutcome, String> {
    let settings = match check_backups(request) {
        Ok(settings) => settings,
        Err(errors) => return Ok(BackupsWriteOutcome::Refused(errors)),
    };
    let value = (settings != BackupSettings::default()).then(|| serde_json::json!(settings));
    Ok(
        match write_key(config_dir, &request.revision, BACKUPS, value)? {
            Some(current) => BackupsWriteOutcome::Stale { current },
            None => BackupsWriteOutcome::Applied,
        },
    )
}

/// The settings a write asks for, or every value it would refuse.
pub(crate) fn check_backups(
    request: &AdminAutomaticBackupsWrite,
) -> Result<BackupSettings, Vec<Diagnostic>> {
    let mut errors = Vec::new();
    if let Err(message) = telegram::check_hh_mm("at", &request.at) {
        errors.push(diagnostic("/at", message));
    }
    let keep = u8::try_from(request.keep)
        .ok()
        .filter(|keep| (1..=BACKUPS_KEEP_MAX).contains(keep));
    if keep.is_none() {
        errors.push(diagnostic(
            "/keep",
            format!("keep must be an integer from 1 to {BACKUPS_KEEP_MAX}"),
        ));
    }
    let Some(keep) = keep.filter(|_| errors.is_empty()) else {
        return Err(errors);
    };
    Ok(BackupSettings {
        enabled: request.enabled,
        at: request.at.clone(),
        keep,
    })
}

/// The `bosco.json` key holding the memory's switches, there only while a value differs from its
/// default, like the backups'.
const MEMORY: &str = "memory";

/// Whether Bosco learns from the owner's conversations, whether new conversations read what is
/// known of him, and how long a conversation rests before it counts as over.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySettings {
    pub learn: bool,
    pub read: bool,
    /// Set by hand only: no screen edits it.
    pub rest_minutes: u16,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            learn: true,
            read: true,
            rest_minutes: 20,
        }
    }
}

/// The settings a `memory` value holds, each absent field at its default.
pub(crate) fn memory_of(value: Option<&serde_json::Value>) -> Result<MemorySettings, String> {
    let Some(value) = value else {
        return Ok(MemorySettings::default());
    };
    let settings: MemorySettings =
        serde_json::from_value(value.clone()).map_err(|error| format!("memory: {error}"))?;
    if !(1..=1440).contains(&settings.rest_minutes) {
        return Err("memory.rest_minutes must be an integer from 1 to 1440".to_owned());
    }
    Ok(settings)
}

/// The memory's settings as `bosco.json` holds them now, and the file's revision.
pub fn read_memory(config_dir: &Path) -> Result<(MemorySettings, String), String> {
    let text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let settings = match &text {
        Some(text) => {
            let document: serde_json::Value = serde_json::from_str(text)
                .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?;
            memory_of(document.get(MEMORY))?
        }
        None => MemorySettings::default(),
    };
    let revision = revision_of(text.as_deref().map(str::as_bytes), None);
    Ok((settings, revision))
}

/// Writes the memory's two switches in `bosco.json` at the revision read; the other values are
/// kept. `Some(current)` when the file is at another revision, nothing written.
pub fn write_memory(
    config_dir: &Path,
    request: &AdminMemoryWrite,
) -> Result<Option<String>, String> {
    let settings = MemorySettings {
        learn: request.learn,
        read: request.read,
        ..read_memory(config_dir)?.0
    };
    let value = (settings != MemorySettings::default()).then(|| serde_json::json!(settings));
    write_key(config_dir, &request.revision, MEMORY, value)
}

/// The `bosco.json` key holding the public address and the trusted proxies. Like the backups'
/// one, it is there only while something is set, so that an older release can start again.
const PUBLIC_ACCESS: &str = "public_access";

/// The two settings as the file holds them, each refused on its own: the command line can stand in
/// for one of them alone.
pub struct SavedAccess {
    pub public_origin: Result<Option<String>, String>,
    pub trusted_proxies: Result<Vec<Network>, String>,
}

impl SavedAccess {
    fn both(reason: String) -> Self {
        Self {
            public_origin: Err(reason.clone()),
            trusted_proxies: Err(reason),
        }
    }

    /// What a host started with `flags` uses. A refused value names the file, the setting and the
    /// option that replaces it.
    pub fn with(self, flags: &PublicAccess) -> Result<PublicAccess, String> {
        let advice = |option: &'static str| {
            move |reason: String| {
                format!(
                    "config/{SETTINGS_FILE}: {reason}; correct it, or start with {option}, which \
                     wins over the file"
                )
            }
        };
        Ok(PublicAccess {
            public_origin: match &flags.public_origin {
                Some(origin) => Some(origin.clone()),
                None => self.public_origin.map_err(advice("--public-origin"))?,
            },
            trusted_proxies: if flags.trusted_proxies.is_empty() {
                self.trusted_proxies.map_err(advice("--trusted-proxy"))?
            } else {
                flags.trusted_proxies.clone()
            },
        })
    }
}

fn access_of(value: Option<&serde_json::Value>) -> SavedAccess {
    #[derive(Default, serde::Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Fields {
        public_origin: serde_json::Value,
        trusted_proxies: serde_json::Value,
    }
    let fields = match value.map(|value| serde_json::from_value::<Fields>(value.clone())) {
        None => Fields::default(),
        Some(Ok(fields)) => fields,
        Some(Err(error)) => return SavedAccess::both(format!("{PUBLIC_ACCESS}: {error}")),
    };
    let origin = match serde_json::from_value::<Option<String>>(fields.public_origin) {
        Ok(origin) => origin.map(|origin| parse_origin(&origin)).transpose(),
        Err(error) => Err(error.to_string()),
    };
    let proxies = match serde_json::from_value::<Option<Vec<String>>>(fields.trusted_proxies) {
        Ok(proxies) => proxies
            .unwrap_or_default()
            .iter()
            .map(|p| p.parse())
            .collect(),
        Err(error) => Err(error.to_string()),
    };
    SavedAccess {
        public_origin: origin.map_err(|e| format!("{PUBLIC_ACCESS}.public_origin: {e}")),
        trusted_proxies: proxies.map_err(|e| format!("{PUBLIC_ACCESS}.trusted_proxies: {e}")),
    }
}

/// The public address and the trusted proxies as `bosco.json` holds them now, and the file's
/// revision.
pub fn read_public_access(config_dir: &Path) -> Result<(SavedAccess, String), String> {
    let text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let document: serde_json::Value = match &text {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?,
        None => serde_json::Value::Null,
    };
    let revision = revision_of(text.as_deref().map(str::as_bytes), None);
    Ok((access_of(document.get(PUBLIC_ACCESS)), revision))
}

/// What one write of the public address and the trusted proxies came to.
#[derive(Clone, Debug, PartialEq)]
pub enum AccessWriteOutcome {
    Applied,
    Stale { current: String },
    Refused(Vec<Diagnostic>),
}

/// Writes both settings in `bosco.json` at the revision read, as they were understood.
pub fn write_public_access(
    config_dir: &Path,
    request: &AdminPublicAccessWrite,
) -> Result<AccessWriteOutcome, String> {
    let mut errors = Vec::new();
    let origin = match request.public_origin.as_deref().map(parse_origin) {
        Some(Err(message)) => {
            errors.push(diagnostic("/public_origin", message));
            None
        }
        Some(Ok(origin)) => Some(origin),
        None => None,
    };
    let mut proxies: Vec<String> = Vec::new();
    for (at, text) in request.trusted_proxies.iter().enumerate() {
        match text.parse::<Network>() {
            Ok(network) => {
                let network = network.to_string();
                if !proxies.contains(&network) {
                    proxies.push(network);
                }
            }
            Err(message) => errors.push(diagnostic(&format!("/trusted_proxies/{at}"), message)),
        }
    }
    if !errors.is_empty() {
        return Ok(AccessWriteOutcome::Refused(errors));
    }
    let mut value = serde_json::Map::new();
    if let Some(origin) = origin {
        value.insert("public_origin".to_owned(), serde_json::json!(origin));
    }
    if !proxies.is_empty() {
        value.insert("trusted_proxies".to_owned(), serde_json::json!(proxies));
    }
    let value = (!value.is_empty()).then_some(serde_json::Value::Object(value));
    Ok(
        match write_key(config_dir, &request.revision, PUBLIC_ACCESS, value)? {
            Some(current) => AccessWriteOutcome::Stale { current },
            None => AccessWriteOutcome::Applied,
        },
    )
}

/// What one settings write came to.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsWriteOutcome {
    Applied(AdminSettingsState),
    Stale { current: String },
    Refused(Vec<Diagnostic>),
}

/// The owner's settings as the files hold them now, with defaults when a file or key is absent.
pub fn read(config_dir: &Path) -> Result<AdminSettingsState, String> {
    let bosco_text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let telegram_text = read_optional(&config_dir.join(CONFIG_FILE))?;
    let auto_tasks = match &bosco_text {
        Some(text) => auto_tasks_of(text)?,
        None => AutoTaskSettings::default(),
    };
    let telegram = if telegram_text.is_some() {
        telegram::config(config_dir)?.map(|config| AdminTelegramSettings {
            quiet_start: config.quiet_start,
            quiet_end: config.quiet_end,
            notify_enabled: config.notify.enabled,
            max_per_hour: config.notify.max_per_hour,
            web_url: config.web_url,
            digest_at: config.digest_at,
        })
    } else {
        None
    };
    let revision = revision_of(
        bosco_text.as_deref().map(str::as_bytes),
        telegram_text.as_deref().map(str::as_bytes),
    );
    Ok(AdminSettingsState {
        revision,
        telegram,
        auto_tasks: wire_auto(auto_tasks),
        applies: APPLIES_RESTART.to_owned(),
    })
}

/// Validates and writes the settings named by `request` at the revision read. Both files are
/// written atomically; the fields the screen does not edit are kept.
pub fn write(
    config_dir: &Path,
    request: &AdminSettingsWrite,
) -> Result<SettingsWriteOutcome, String> {
    let mut errors = Vec::new();
    let auto_tasks = validate_auto_tasks(&request.auto_tasks, &mut errors);
    let telegram = match &request.telegram {
        Some(settings) => validate_telegram(settings, &mut errors),
        None => None,
    };
    if !errors.is_empty() {
        return Ok(SettingsWriteOutcome::Refused(errors));
    }
    let auto_tasks = auto_tasks.expect("validated automatic-task bounds");
    let telegram_path = config_dir.join(CONFIG_FILE);
    let bosco_path = config_dir.join(SETTINGS_FILE);
    let bosco_old = read_optional(&bosco_path)?;
    let telegram_old = read_optional(&telegram_path)?;
    match (&telegram_old, &request.telegram) {
        (Some(_), None) => {
            return Ok(SettingsWriteOutcome::Refused(vec![diagnostic(
                "/telegram",
                "telegram settings are required while config/telegram.json exists",
            )]));
        }
        (None, Some(_)) => {
            return Ok(SettingsWriteOutcome::Refused(vec![diagnostic(
                "/telegram",
                "Telegram is not set up yet: set it up first, then these settings",
            )]));
        }
        _ => {}
    }
    let current = revision_of(
        bosco_old.as_deref().map(str::as_bytes),
        telegram_old.as_deref().map(str::as_bytes),
    );
    if request.revision != current {
        return Ok(SettingsWriteOutcome::Stale { current });
    }
    let bosco_bytes = bosco_bytes(bosco_old.as_deref(), auto_tasks)?;
    let telegram_bytes = match (&telegram_old, &telegram) {
        (Some(text), Some(settings)) => Some(telegram_bytes(text, settings)?),
        _ => None,
    };
    crate::dirs::create_private(config_dir).map_err(|error| error.to_string())?;
    let telegram_file = telegram_bytes
        .as_deref()
        .filter(|_| telegram_old.is_some())
        .map(|bytes| (telegram_path.as_path(), bytes));
    write_pair(
        &bosco_path,
        &bosco_bytes,
        telegram_file,
        bosco_old.as_deref(),
    )?;
    let revision = revision_of(Some(&bosco_bytes), telegram_bytes.as_deref());
    Ok(SettingsWriteOutcome::Applied(AdminSettingsState {
        revision,
        telegram,
        auto_tasks: wire_auto(auto_tasks),
        applies: APPLIES_RESTART.to_owned(),
    }))
}

/// Each session reads these keys of `config.json` when it starts: a save applies to the
/// conversations opened or resumed afterwards, without a restart.
const APPLIES_NEW_CONVERSATIONS: &str = "new_conversations";

/// The lowest summary chunk the page writes, in tokens (bytes / 4). A chunk must hold at least
/// one call with its whole result, and one tool result is bounded at 64 KiB, so 16 384 tokens,
/// before its JSON escaping and the call itself; below that a long conversation holding one can
/// no longer be compacted. A hand-written file keeps what the harness accepts.
pub const CHUNK_TOKENS_FLOOR: u64 = 20_000;

/// The dotted key of each conversation setting, under its wire name.
const CONVERSATION_KEYS: [(&str, &str); 3] = [
    ("review", "permissions.review"),
    ("compaction_writer", "compaction.writer"),
    ("chunk_tokens", "compaction.chunk_tokens"),
];

/// What one write of the conversation settings came to.
#[derive(Debug)]
pub enum ConversationWriteOutcome {
    Applied(AdminConversationSettings),
    Stale {
        current: String,
    },
    Refused(Vec<Diagnostic>),
    /// The review would change to `off` or `on` without the owner's confirmation.
    Unconfirmed,
}

enum ConversationWriteError {
    Stale(String),
    Refused(Vec<Diagnostic>),
    Unconfirmed,
    File(SettingsError),
}

impl From<SettingsError> for ConversationWriteError {
    fn from(error: SettingsError) -> Self {
        Self::File(error)
    }
}

/// The values the harness's own getters accept, a refused one reported at its field. A refused
/// review is off, as a session reads it; the others stop a session from starting, and show
/// their default until they are corrected.
fn conversation_values(settings: &Settings) -> (AdminConversationValues, Vec<Diagnostic>) {
    let defaults = Settings::default();
    let mut problems = Vec::new();
    let review = settings.permissions_review().unwrap_or_else(|error| {
        problems.push(diagnostic("/review", error));
        ReviewMode::Off
    });
    let compaction_writer = settings.compaction_writer().unwrap_or_else(|error| {
        problems.push(diagnostic("/compaction_writer", error));
        defaults.compaction_writer().unwrap_or_default()
    });
    let chunk_tokens = settings.compaction_chunk_tokens().unwrap_or_else(|error| {
        problems.push(diagnostic("/chunk_tokens", error));
        defaults.compaction_chunk_tokens().unwrap_or_default()
    });
    let values = AdminConversationValues {
        review: review.as_str().to_owned(),
        compaction_writer: compaction_writer.to_owned(),
        chunk_tokens,
    };
    (values, problems)
}

fn conversation_state(settings: &Settings, revision: String) -> AdminConversationSettings {
    let (values, problems) = conversation_values(settings);
    AdminConversationSettings {
        revision,
        values,
        defaults: conversation_values(&Settings::default()).0,
        chunk_tokens_min: CHUNK_TOKENS_FLOOR,
        set: CONVERSATION_KEYS
            .iter()
            .filter(|(_, key)| settings.get_dotted(key).is_some())
            .map(|(name, _)| (*name).to_owned())
            .collect(),
        problems,
        metacognition_assigned: settings.get_dotted("layers.metacognition").is_some(),
        applies: APPLIES_NEW_CONVERSATIONS.to_owned(),
    }
}

/// The conversation settings as `config.json` holds them now.
pub fn read_conversations(config_dir: &Path) -> Result<AdminConversationSettings, SettingsError> {
    let (settings, revision) = withnav_harness::settings::load_with_revision(config_dir)?;
    Ok(conversation_state(&settings, revision))
}

/// Sets the three values of `request` in `settings`, or says every one the save refuses.
fn set_conversations(
    settings: &mut Settings,
    request: &AdminConversationWrite,
) -> Result<(), Vec<Diagnostic>> {
    let held = conversation_values(settings).0;
    // A lower value already in the file is carried over unchanged by a save of the others.
    if let Some(chunk) = request.chunk_tokens
        && chunk < CHUNK_TOKENS_FLOOR
        && !(chunk == held.chunk_tokens && chunk > 0)
    {
        return Err(vec![diagnostic(
            "/chunk_tokens",
            format!("compaction.chunk_tokens must be at least {CHUNK_TOKENS_FLOOR}"),
        )]);
    }
    for (name, key) in CONVERSATION_KEYS {
        let value = match name {
            "review" => serde_json::json!(request.review),
            "compaction_writer" => serde_json::json!(request.compaction_writer),
            _ => serde_json::json!(request.chunk_tokens),
        };
        settings.set_dotted(key, value);
    }
    let problems = conversation_values(settings).1;
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// Every value of `request` the save would refuse, writing nothing.
pub(crate) fn check_conversations(
    config_dir: &Path,
    request: &AdminConversationWrite,
) -> Result<Vec<Diagnostic>, SettingsError> {
    let (mut settings, _) = withnav_harness::settings::load_with_revision(config_dir)?;
    Ok(set_conversations(&mut settings, request)
        .err()
        .unwrap_or_default())
}

/// Writes the three settings at the revision read, under the lock every writer of `config.json`
/// takes; every other key is kept.
pub fn write_conversations(
    config_dir: &Path,
    request: &AdminConversationWrite,
) -> Result<ConversationWriteOutcome, SettingsError> {
    let written = withnav_harness::settings::update(config_dir, |settings, revision| {
        if request.revision != revision {
            return Err(ConversationWriteError::Stale(revision.to_owned()));
        }
        let before = conversation_values(settings).0.review;
        set_conversations(settings, request).map_err(ConversationWriteError::Refused)?;
        let (after, _) = conversation_values(settings);
        // `on` lets a model allow a call the owner would have been asked about; `off` drops the
        // second opinion altogether. `shadow` never answers a question.
        if after.review != before && after.review != "shadow" && !request.confirm_review {
            return Err(ConversationWriteError::Unconfirmed);
        }
        Ok(())
    });
    Ok(match written {
        Ok(()) => ConversationWriteOutcome::Applied(read_conversations(config_dir)?),
        Err(ConversationWriteError::Stale(current)) => ConversationWriteOutcome::Stale { current },
        Err(ConversationWriteError::Refused(errors)) => ConversationWriteOutcome::Refused(errors),
        Err(ConversationWriteError::Unconfirmed) => ConversationWriteOutcome::Unconfirmed,
        Err(ConversationWriteError::File(error)) => return Err(error),
    })
}

pub(crate) fn validate_telegram(
    settings: &AdminTelegramSettings,
    errors: &mut Vec<Diagnostic>,
) -> Option<AdminTelegramSettings> {
    let before = errors.len();
    if let Err(message) = telegram::check_hh_mm("quiet_start", &settings.quiet_start) {
        errors.push(diagnostic("/telegram/quiet_start", message));
    }
    if let Err(message) = telegram::check_hh_mm("quiet_end", &settings.quiet_end) {
        errors.push(diagnostic("/telegram/quiet_end", message));
    }
    if errors.len() == before && settings.quiet_start == settings.quiet_end {
        errors.push(diagnostic(
            "/telegram/quiet_end",
            "quiet_end must differ from quiet_start",
        ));
    }
    if let Some(digest) = settings.digest_at.as_deref()
        && let Err(message) = telegram::check_hh_mm("digest_at", digest)
    {
        errors.push(diagnostic("/telegram/digest_at", message));
    }
    let limit = telegram::max_per_hour_limit();
    if !(1..=limit).contains(&settings.max_per_hour) {
        errors.push(diagnostic(
            "/telegram/max_per_hour",
            format!("notify.max_per_hour is between 1 and {limit}"),
        ));
    }
    let web_url = match settings.web_url.as_deref() {
        Some(url) => match telegram::web_app_url(url) {
            Ok(normalized) => Some(normalized),
            Err(message) => {
                errors.push(diagnostic("/telegram/web_url", message));
                None
            }
        },
        None => None,
    };
    if errors.len() != before {
        return None;
    }
    Some(AdminTelegramSettings {
        quiet_start: settings.quiet_start.clone(),
        quiet_end: settings.quiet_end.clone(),
        notify_enabled: settings.notify_enabled,
        max_per_hour: settings.max_per_hour,
        web_url,
        digest_at: settings.digest_at.clone(),
    })
}

pub(crate) fn validate_auto_tasks(
    settings: &AdminAutoTaskSettings,
    errors: &mut Vec<Diagnostic>,
) -> Option<AutoTaskSettings> {
    let bound = |field: &str, value: u64, errors: &mut Vec<Diagnostic>| -> Option<usize> {
        if (1..=100).contains(&value) {
            Some(usize::try_from(value).unwrap_or(100))
        } else {
            errors.push(diagnostic(
                &format!("/auto_tasks/{field}"),
                format!("auto_tasks.{field} must be an integer from 1 to 100"),
            ));
            None
        }
    };
    let per_persona = bound("per_persona", settings.per_persona, errors);
    let total = bound("total", settings.total, errors);
    let per_hour = bound("per_hour", settings.per_hour, errors);
    match (per_persona, total, per_hour) {
        (Some(per_persona), Some(total), Some(per_hour)) => Some(AutoTaskSettings {
            per_persona,
            total,
            per_hour,
        }),
        _ => None,
    }
}

fn bosco_bytes(existing: Option<&str>, auto_tasks: AutoTaskSettings) -> Result<Vec<u8>, String> {
    let mut document: serde_json::Value = match existing {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?,
        None => serde_json::json!({}),
    };
    let Some(object) = document.as_object_mut() else {
        return Err(format!("{SETTINGS_FILE} is not a JSON object"));
    };
    object.insert(
        "auto_tasks".to_owned(),
        serde_json::json!({
            "per_persona": auto_tasks.per_persona,
            "total": auto_tasks.total,
            "per_hour": auto_tasks.per_hour,
        }),
    );
    serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("{SETTINGS_FILE}: cannot encode: {error}"))
}

fn telegram_bytes(existing: &str, settings: &AdminTelegramSettings) -> Result<Vec<u8>, String> {
    let mut document: serde_json::Value = serde_json::from_str(existing)
        .map_err(|error| format!("{CONFIG_FILE}: cannot parse: {error}"))?;
    let Some(object) = document.as_object_mut() else {
        return Err(format!("{CONFIG_FILE} is not a JSON object"));
    };
    {
        let notify = object
            .entry("notify".to_owned())
            .or_insert_with(|| serde_json::json!({}));
        let Some(notify) = notify.as_object_mut() else {
            return Err(format!("{CONFIG_FILE}: notify is not an object"));
        };
        notify.insert(
            "enabled".to_owned(),
            serde_json::json!(settings.notify_enabled),
        );
        notify.insert(
            "max_per_hour".to_owned(),
            serde_json::json!(settings.max_per_hour),
        );
    }
    object.insert(
        "quiet_start".to_owned(),
        serde_json::json!(settings.quiet_start),
    );
    object.insert(
        "quiet_end".to_owned(),
        serde_json::json!(settings.quiet_end),
    );
    match &settings.digest_at {
        Some(at) => {
            object.insert("digest_at".to_owned(), serde_json::json!(at));
        }
        None => {
            object.insert("digest_at".to_owned(), serde_json::Value::Null);
        }
    }
    match &settings.web_url {
        Some(url) => {
            object.insert("web_url".to_owned(), serde_json::json!(url));
        }
        None => {
            object.remove("web_url");
        }
    }
    serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("{CONFIG_FILE}: cannot encode: {error}"))
}

fn auto_tasks_of(text: &str) -> Result<AutoTaskSettings, String> {
    let document: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?;
    let object = document
        .as_object()
        .ok_or_else(|| format!("{SETTINGS_FILE} is not a JSON object"))?;
    parse_auto_tasks(object.get("auto_tasks").cloned())
}

fn wire_auto(auto_tasks: AutoTaskSettings) -> AdminAutoTaskSettings {
    AdminAutoTaskSettings {
        per_persona: auto_tasks.per_persona as u64,
        total: auto_tasks.total as u64,
        per_hour: auto_tasks.per_hour as u64,
    }
}

pub(crate) fn revision_of(bosco: Option<&[u8]>, telegram: Option<&[u8]>) -> String {
    let mut hasher = Sha256::new();
    for bytes in [bosco, telegram] {
        match bytes {
            Some(bytes) => {
                hasher.update([1u8]);
                hasher.update((bytes.len() as u64).to_be_bytes());
                hasher.update(bytes);
            }
            None => hasher.update([0u8]),
        }
    }
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub(crate) fn diagnostic(path: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: "invalid".to_owned(),
        path: path.to_owned(),
        step_id: None,
        message: message.into(),
    }
}

/// Replaces `target` with `bytes`, readable by its owner alone, through a private sibling.
pub(crate) fn write_private(target: &Path, bytes: &[u8]) -> Result<(), String> {
    Staged::stage(target, bytes)?.commit()
}

/// One file written to a private sibling, waiting to be renamed over its target.
struct Staged {
    target: std::path::PathBuf,
    staged: std::path::PathBuf,
}

impl Staged {
    fn stage(target: &Path, bytes: &[u8]) -> Result<Self, String> {
        use std::io::Write;
        let dir = target
            .parent()
            .ok_or_else(|| format!("{} has no folder", target.display()))?;
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("{} has no file name", target.display()))?;
        let staged = dir.join(format!(".{name}.{}.new", ulid::Ulid::generate()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = (|| {
            let mut file = options.open(&staged)?;
            file.write_all(bytes)?;
            file.sync_all()
        })();
        if let Err(error) = written {
            let _ = std::fs::remove_file(&staged);
            return Err(format!("{}: {error}", target.display()));
        }
        Ok(Self {
            target: target.to_path_buf(),
            staged,
        })
    }

    fn commit(self) -> Result<(), String> {
        let result = std::fs::rename(&self.staged, &self.target);
        if result.is_err() {
            let _ = std::fs::remove_file(&self.staged);
        } else if let Some(dir) = self.target.parent() {
            let _ = std::fs::File::open(dir).and_then(|folder| folder.sync_all());
        }
        result.map_err(|error| format!("{}: {error}", self.target.display()))
    }

    fn discard(self) {
        let _ = std::fs::remove_file(&self.staged);
    }
}

/// Writes both files of the settings: both siblings are written first, then renamed over their
/// targets. If the second rename fails, the first target is put back as it was, so a failed save
/// leaves both files unchanged.
fn write_pair(
    bosco_path: &Path,
    bosco_bytes: &[u8],
    telegram: Option<(&Path, &[u8])>,
    bosco_old: Option<&str>,
) -> Result<(), String> {
    let bosco = Staged::stage(bosco_path, bosco_bytes)?;
    let telegram = match telegram {
        Some((path, bytes)) => match Staged::stage(path, bytes) {
            Ok(staged) => Some(staged),
            Err(error) => {
                bosco.discard();
                return Err(error);
            }
        },
        None => None,
    };
    if let Err(error) = bosco.commit() {
        if let Some(staged) = telegram {
            staged.discard();
        }
        return Err(error);
    }
    if let Some(staged) = telegram
        && let Err(error) = staged.commit()
    {
        match bosco_old {
            Some(old) => {
                if let Err(restore) =
                    crate::persona_editor::write_atomically(bosco_path, old.as_bytes())
                {
                    tracing::error!(%restore, "putting the settings file back failed");
                }
            }
            None => {
                if let Err(restore) = std::fs::remove_file(bosco_path) {
                    tracing::error!(%restore, "removing the settings file failed");
                }
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a settings pair whose second target cannot be renamed over (a folder in its place)
    // When both files are written
    // Then the write fails and the first file still holds its earlier bytes
    #[test]
    fn a_failed_second_rename_leaves_the_first_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let bosco = dir.path().join(SETTINGS_FILE);
        std::fs::write(&bosco, "old settings").unwrap();
        let telegram = dir.path().join(CONFIG_FILE);
        std::fs::create_dir(&telegram).unwrap();
        let outcome = write_pair(
            &bosco,
            br#"{"auto_tasks":{"per_persona":2,"total":4,"per_hour":6}}"#,
            Some((&telegram, br#"{"owner_user_id":7,"chat_id":7}"#)),
            Some("old settings"),
        );
        assert!(outcome.is_err(), "{outcome:?}");
        assert_eq!(std::fs::read_to_string(&bosco).unwrap(), "old settings");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().ends_with(".new"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
