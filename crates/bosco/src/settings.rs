//! The owner's settings kept in `config/bosco.json` and `config.json`: read them for the
//! Administration screen and write them atomically, preserving the fields the screen does not
//! edit. Both files stay hand-editable; the revision is the SHA-256 of their bytes, so a hand
//! edit or another save is seen as a stale form.

use std::path::Path;

use bosco_core::api::admin::{
    AdminAutoTaskSettings, AdminAutomaticBackupsWrite, AdminConversationSettings,
    AdminConversationValues, AdminConversationWrite, AdminPublicAccessWrite, AdminSettings,
    AdminTimeZoneWrite,
};
use bosco_core::api::web::Diagnostic;
use bosco_core::time::zone::{DEFAULT_ZONE, named_zone};
use sha2::{Digest, Sha256};
use withnav_harness::settings::{ReviewMode, Settings, SettingsError};

use crate::dirs::{SETTINGS_FILE, parse_auto_tasks};
use crate::private_file::write_private;
use crate::public_access::{Network, PublicAccess, parse_origin};
use crate::telegram;

/// The public address and the trusted proxies are bound at start: a save applies at the next.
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
    read_document(config_dir)
        .is_ok_and(|(document, _)| authentication_off(document.get(AUTHENTICATION)) == Ok(true))
}

/// The `bosco.json` key holding the owner's zone.
const TIMEZONE: &str = "timezone";

/// Why a setting was not saved: nothing is written.
#[derive(Debug)]
pub enum NotSaved {
    /// The file moved since it was read; the revision it is at now.
    Stale(String),
    Refused(Vec<Diagnostic>),
    /// The review would change to `off` or `on` without the owner's confirmation.
    Unconfirmed,
    /// The retention would erase this many runs at once, more than the owner confirmed.
    WouldErase(u64),
    /// `config.json` cannot be used.
    Unreadable(String),
    Failed(String),
}

impl From<String> for NotSaved {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl From<SettingsError> for NotSaved {
    fn from(error: SettingsError) -> Self {
        Self::Unreadable(error.to_string())
    }
}

/// `bosco.json` as it is now, `null` without the file, and its revision.
fn read_document(config_dir: &Path) -> Result<(serde_json::Value, String), String> {
    let text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let document = match &text {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?,
        None => serde_json::Value::Null,
    };
    Ok((document, revision_of(text.as_deref().map(str::as_bytes))))
}

/// Writes `key` of `bosco.json`, or removes it, at the revision read; other keys are kept and
/// a file that would not change is not written.
fn write_key(
    config_dir: &Path,
    revision: &str,
    key: &str,
    value: Option<serde_json::Value>,
) -> Result<(), NotSaved> {
    let (document, current) = read_document(config_dir)?;
    if revision != current {
        return Err(NotSaved::Stale(current));
    }
    let mut object = match document {
        serde_json::Value::Null => serde_json::Map::new(),
        serde_json::Value::Object(object) => object,
        _ => return Err(format!("{SETTINGS_FILE} is not a JSON object").into()),
    };
    if object.get(key) == value.as_ref() {
        return Ok(());
    }
    match value {
        Some(value) => object.insert(key.to_owned(), value),
        None => object.remove(key),
    };
    let bytes = serde_json::to_vec_pretty(&object)
        .map_err(|error| format!("{SETTINGS_FILE}: cannot encode: {error}"))?;
    crate::dirs::create_private(config_dir).map_err(|error| error.to_string())?;
    write_private(&config_dir.join(SETTINGS_FILE), &bytes)?;
    Ok(())
}

/// The owner's zone as `bosco.json` names it, the default one without the key, and the
/// file's revision.
pub fn read_time_zone(config_dir: &Path) -> Result<(&'static str, String), String> {
    let (document, revision) = read_document(config_dir)?;
    Ok((time_zone_of(document.get(TIMEZONE))?, revision))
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

/// Writes the owner's zone in `bosco.json` at the revision read; returns the zone written.
pub fn write_time_zone(
    config_dir: &Path,
    request: &AdminTimeZoneWrite,
) -> Result<&'static str, NotSaved> {
    let Some((name, _)) = named_zone(&request.timezone) else {
        return Err(NotSaved::Refused(vec![diagnostic(
            "/timezone",
            format!("timezone must be an IANA name such as {DEFAULT_ZONE}, or UTC"),
        )]));
    };
    let value = Some(serde_json::json!(name));
    write_key(config_dir, &request.revision, TIMEZONE, value)?;
    Ok(name)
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
    let (document, revision) = read_document(config_dir)?;
    Ok((backups_of(document.get(BACKUPS))?, revision))
}

/// Writes the automatic backups' settings in `bosco.json` at the revision read.
pub fn write_backups(
    config_dir: &Path,
    request: &AdminAutomaticBackupsWrite,
) -> Result<(), NotSaved> {
    let settings = check_backups(request).map_err(NotSaved::Refused)?;
    let value = (settings != BackupSettings::default()).then(|| serde_json::json!(settings));
    write_key(config_dir, &request.revision, BACKUPS, value)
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

/// The `bosco.json` key holding the automatic-task bounds.
const AUTO_TASKS: &str = "auto_tasks";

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
    let (document, revision) = read_document(config_dir)?;
    Ok((access_of(document.get(PUBLIC_ACCESS)), revision))
}

/// Writes both settings in `bosco.json` at the revision read, as they were understood.
pub fn write_public_access(
    config_dir: &Path,
    request: &AdminPublicAccessWrite,
) -> Result<(), NotSaved> {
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
        return Err(NotSaved::Refused(errors));
    }
    let mut value = serde_json::Map::new();
    if let Some(origin) = origin {
        value.insert("public_origin".to_owned(), serde_json::json!(origin));
    }
    if !proxies.is_empty() {
        value.insert("trusted_proxies".to_owned(), serde_json::json!(proxies));
    }
    let value = (!value.is_empty()).then_some(serde_json::Value::Object(value));
    write_key(config_dir, &request.revision, PUBLIC_ACCESS, value)
}

/// The automatic-task bounds as `bosco.json` holds them now, defaults without them, and the
/// file's revision.
pub fn read(config_dir: &Path) -> Result<AdminSettings, String> {
    let (document, revision) = read_document(config_dir)?;
    let auto = parse_auto_tasks(document.get(AUTO_TASKS).cloned())?;
    Ok(AdminSettings {
        revision,
        auto_tasks: AdminAutoTaskSettings {
            per_persona: auto.per_persona as u64,
            total: auto.total as u64,
            per_hour: auto.per_hour as u64,
        },
    })
}

/// Writes the automatic-task bounds in `bosco.json` at the revision read.
pub fn write(config_dir: &Path, request: &AdminSettings) -> Result<AdminSettings, NotSaved> {
    let errors = check_auto_tasks(&request.auto_tasks);
    if !errors.is_empty() {
        return Err(NotSaved::Refused(errors));
    }
    let value = Some(serde_json::json!(request.auto_tasks));
    write_key(config_dir, &request.revision, AUTO_TASKS, value)?;
    Ok(read(config_dir)?)
}

/// A save applies to new conversations and, from their next message, to the open ones.
const APPLIES_NEXT_MESSAGE: &str = "next_message";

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
        applies: APPLIES_NEXT_MESSAGE.to_owned(),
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
) -> Result<AdminConversationSettings, NotSaved> {
    withnav_harness::settings::update(config_dir, |settings, revision| {
        if request.revision != revision {
            return Err(NotSaved::Stale(revision.to_owned()));
        }
        let before = conversation_values(settings).0.review;
        set_conversations(settings, request).map_err(NotSaved::Refused)?;
        let (after, _) = conversation_values(settings);
        // `on` lets a model allow a call the owner would have been asked about; `off` drops the
        // second opinion altogether. `shadow` never answers a question.
        if after.review != before && after.review != "shadow" && !request.confirm_review {
            return Err(NotSaved::Unconfirmed);
        }
        Ok(())
    })?;
    Ok(read_conversations(config_dir)?)
}

/// Every automatic-task bound the save would refuse.
pub(crate) fn check_auto_tasks(settings: &AdminAutoTaskSettings) -> Vec<Diagnostic> {
    [
        ("per_persona", settings.per_persona),
        ("total", settings.total),
        ("per_hour", settings.per_hour),
    ]
    .into_iter()
    .filter(|(_, value)| !(1..=100).contains(value))
    .map(|(field, _)| {
        diagnostic(
            &format!("/auto_tasks/{field}"),
            format!("auto_tasks.{field} must be an integer from 1 to 100"),
        )
    })
    .collect()
}

pub(crate) fn revision_of(bytes: Option<&[u8]>) -> String {
    match bytes {
        Some(bytes) => format!("sha256:{}", hex::encode(Sha256::digest(bytes))),
        None => "absent".to_owned(),
    }
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub(crate) fn diagnostic(path: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("invalid", path, message)
}
