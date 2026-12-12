//! The inbound mail poller of `serve`: one mailbox folder the owner configures in
//! `config/mail-intake.json`, read only, through the existing readers ([`crate::mail`]: the
//! synthetic folder of message files, or one Thunderbird account and folder through its own MCP
//! server, never a persona's). Without that file nothing here runs and no mailbox is read.
//!
//! Each poll reads the folder through the reader, keeps the messages received since the floor
//! (the first poll's time minus `backfill_days`), and records them in the engine's intake
//! ledger (`engine.db`): by id, position and a digest of their content, never the content. A
//! message read again with the same content is a duplicate; with another content, a conflict
//! counted on the first. A failed read records the reader's error and moves nothing: a failure
//! is never an empty folder.
//!
//! Then screening: the seam where a local filter ([`MailFilter`]) will decide whether a message
//! goes on (passed) or is set aside for the owner. None ships yet, so every message stays
//! `awaiting_filter`: nothing is decided, admitted to a workflow or shown to a model, and the
//! processing cursor, which moves only past screened messages, stays where it is. No body is
//! kept, so the reader reads them again until a filter screens them: its window never starts
//! after the oldest message awaiting screening, nor before the floor. A message read with
//! another content than it was recorded with is never screened: it stays awaiting, a conflict
//! the owner sees, and the cursor stays before it. The owner reads the intake's health and counts
//! at `GET /api/v1/mail/intake`; no message's sender, subject or body is ever logged or shown.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use assistant_engine::{Engine, IntakeEntry, Screened};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::json;
use sha2::Digest;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::mail::{
    Baseline, FixtureSource, History, Mail, MailSource, ThunderbirdConfig, ThunderbirdSource,
};

/// The opt-in file, in the assistant's configuration directory.
pub const CONFIG_FILE: &str = "mail-intake.json";
/// The most messages one poll may hold: more is a failed poll, never a partial one.
pub const MAX_BATCH: usize = 1000;
const MAX_BACKFILL_DAYS: u64 = 90;

/// `config/mail-intake.json`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    source: SourceConfig,
    #[serde(default = "default_poll")]
    poll_seconds: u64,
    #[serde(default = "default_backfill")]
    backfill_days: u64,
    /// The mail filter, off when absent.
    #[serde(default)]
    filter: Option<FilterConfig>,
    /// The invoice extractor, off when absent; only beside the filter.
    #[serde(default)]
    extractor: Option<ExtractorConfig>,
}

/// `"extractor": {"model": "<models.json alias, chat API, loopback>"}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtractorConfig {
    model: String,
}

/// `"filter": {"model": "<models.json alias, System One API>", "threshold"?: 0.5}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilterConfig {
    model: String,
    #[serde(default = "default_threshold")]
    threshold: f64,
}

fn default_threshold() -> f64 {
    0.5
}

fn default_poll() -> u64 {
    300
}

fn default_backfill() -> u64 {
    1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum SourceConfig {
    /// The synthetic mailbox: a folder of message files ([`crate::mailbox`]).
    Fixture { dir: std::path::PathBuf },
    /// One Thunderbird account and folder, through the Thunderbird MCP server it declares.
    Thunderbird(ThunderbirdConfig),
}

/// A filter deciding, for one message, whether it is clean (it then waits for extraction) or
/// set aside for the owner. It never gives the message to a model with tools.
pub trait MailFilter: Send + Sync {
    /// The verdict, or why none could be reached: the message then stays awaiting and is
    /// screened again at the next poll.
    fn screen<'a>(&'a self, mail: &'a Mail) -> BoxFuture<'a, Result<Screened, FilterFailure>>;
}

/// Why a filter reached no verdict: a fixed text, never mail content or an endpoint's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterFailure(pub &'static str);

/// What one poll did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollReport {
    /// The read failed: nothing was recorded and nothing moved.
    pub failed: bool,
    pub read: usize,
    /// Read but received before the floor: never taken in.
    pub before_floor: usize,
    pub new: usize,
    pub duplicates: usize,
    pub conflicts: usize,
    pub screened: usize,
    /// Messages awaiting the filter after this poll.
    pub awaiting: usize,
    /// The filter reached no verdict for a message: it and the ones after it stay awaiting, and
    /// the source's health says so.
    pub filter_failed: bool,
    /// Clean messages extracted this poll, and those of them that were invoices (each one event).
    pub extracted: usize,
    pub invoices: usize,
    pub receipts: usize,
    /// The extractor reached no answer for a message: it and the ones after it stay awaiting.
    pub extract_failed: bool,
}

/// The configured intake.
pub struct MailIntake {
    engine: Engine,
    source: Box<dyn MailSource>,
    source_id: String,
    kind: &'static str,
    poll: Duration,
    backfill: Duration,
    filter: Option<Arc<dyn MailFilter>>,
    extractor: Option<Arc<dyn crate::mail_extractor::MailExtractor>>,
}

/// What the owner's status route needs: which source the intake records under.
#[derive(Clone, Debug)]
pub struct IntakeInfo {
    pub source_id: String,
    pub kind: &'static str,
    /// Whether a mail filter screens what is read.
    pub filter: bool,
    /// Whether an extractor reads invoices out of clean mail.
    pub extractor: bool,
}

impl MailIntake {
    /// The intake `config/mail-intake.json` describes, its reader started; `Ok(None)` without
    /// the file, nothing started. Call inside a Tokio runtime.
    ///
    /// # Errors
    /// A malformed file, a reader configuration refused, or a bound out of range. The error
    /// names the file and the rule, never a configured value.
    pub fn from_config(config_dir: &Path, engine: &Engine) -> Result<Option<Self>, String> {
        let path = config_dir.join(CONFIG_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let invalid = |rule: &str| format!("{}: {rule}", path.display());
        let config: Config = serde_json::from_str(&text).map_err(|_| {
            invalid(
                "expected {\"source\": {\"fixture\": {\"dir\"}} or {\"thunderbird\": {...}}, \
                 \"poll_seconds\"?, \"backfill_days\"?}",
            )
        })?;
        if !(30..=86_400).contains(&config.poll_seconds) {
            return Err(invalid("poll_seconds is between 30 and 86400"));
        }
        if config.backfill_days > MAX_BACKFILL_DAYS {
            return Err(invalid("backfill_days is at most 90"));
        }
        let filter = match &config.filter {
            None => None,
            Some(filter) => {
                if !(filter.threshold > 0.0 && filter.threshold <= 1.0) {
                    return Err(invalid("the filter's threshold is above 0 and at most 1"));
                }
                Some(Arc::new(
                    crate::mail_filter::DecisionFilter::from_alias(
                        config_dir,
                        &filter.model,
                        filter.threshold,
                    )
                    .map_err(|rule| invalid(&rule))?,
                ) as Arc<dyn MailFilter>)
            }
        };
        let (source, kind, scope): (Box<dyn MailSource>, &'static str, String) = match config.source
        {
            SourceConfig::Fixture { dir } => {
                if !dir.is_absolute() {
                    return Err(invalid("the fixture dir is an absolute path"));
                }
                let scope = dir.display().to_string();
                (Box::new(FixtureSource::new(dir)), "mail_fixture", scope)
            }
            SourceConfig::Thunderbird(thunderbird) => {
                let scope = format!("{}/{}", thunderbird.account_id, thunderbird.folder_path);
                let source = ThunderbirdSource::start(thunderbird)
                    .map_err(|_| invalid("the Thunderbird configuration is refused"))?;
                (Box::new(source), "mail_thunderbird", scope)
            }
        };
        let mut intake = Self::new(
            engine,
            source,
            kind,
            &scope,
            Duration::from_secs(config.poll_seconds),
            Duration::from_secs(config.backfill_days * 86_400),
        );
        intake.filter = filter;
        intake.extractor = match &config.extractor {
            None => None,
            Some(_) if intake.filter.is_none() => {
                return Err(invalid(
                    "an extractor reads only mail the filter found clean: configure the filter",
                ));
            }
            Some(extractor) => Some(Arc::new(
                crate::mail_extractor::ChatExtractor::from_alias(config_dir, &extractor.model)
                    .map_err(|rule| invalid(&rule))?,
            )),
        };
        Ok(Some(intake))
    }

    /// An intake over `source` (tests use a scripted reader).
    #[doc(hidden)]
    pub fn new(
        engine: &Engine,
        source: Box<dyn MailSource>,
        kind: &'static str,
        scope: &str,
        poll: Duration,
        backfill: Duration,
    ) -> Self {
        let digest = sha2::Sha256::digest(format!("{kind}\n{scope}").as_bytes());
        Self {
            engine: engine.clone(),
            source,
            source_id: format!("mail:{}", &hex::encode(digest)[..16]),
            kind,
            poll,
            backfill,
            filter: None,
            extractor: None,
        }
    }

    /// This intake with `extractor` reading invoices out of clean mail (tests).
    #[doc(hidden)]
    pub fn with_extractor(
        mut self,
        extractor: Arc<dyn crate::mail_extractor::MailExtractor>,
    ) -> Self {
        self.extractor = Some(extractor);
        self
    }

    /// This intake with `filter` screening its messages (tests).
    #[doc(hidden)]
    pub fn with_filter(mut self, filter: Arc<dyn MailFilter>) -> Self {
        self.filter = Some(filter);
        self
    }

    pub fn info(&self) -> IntakeInfo {
        IntakeInfo {
            source_id: self.source_id.clone(),
            kind: self.kind,
            filter: self.filter.is_some(),
            extractor: self.extractor.is_some(),
        }
    }

    /// Polls until the task running it is dropped, on the engine's clock.
    pub async fn run(self) {
        loop {
            if let Err(error) = self.poll_once().await {
                tracing::error!(%error, "mail intake: the engine refused a poll's record");
            }
            let next = self.engine.now() + self.poll;
            self.engine.wait_until(next).await;
        }
    }

    /// One poll: read, record, screen.
    ///
    /// # Errors
    /// Only the engine's own failure to record; a reader's failure is recorded and reported in
    /// [`PollReport::failed`].
    pub async fn poll_once(&self) -> Result<PollReport, assistant_engine::EngineError> {
        let state = self
            .engine
            .mail_intake_begin(&self.source_id, self.kind, self.backfill)
            .await?;
        let instant =
            |ms: i64| OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok();
        let history = History {
            baseline: state.baseline.as_deref().and_then(baseline_from),
            admitted_dates: state
                .received_ms
                .iter()
                .filter_map(|ms| instant(*ms))
                .collect(),
            floor: instant(state.floor_ms),
            pending_since: state.unfinished_since_ms.and_then(instant),
        };
        let now = OffsetDateTime::from(self.engine.now());
        let batch = match self
            .source
            .read(state.cursor.as_deref(), now, &history)
            .await
        {
            Ok(batch) if batch.mails.len() > MAX_BATCH => {
                self.engine
                    .mail_intake_failed(
                        &self.source_id,
                        &format!("the folder gave more than {MAX_BATCH} messages in one poll"),
                    )
                    .await?;
                return Ok(PollReport {
                    failed: true,
                    ..PollReport::default()
                });
            }
            Ok(batch) => batch,
            Err(error) => {
                self.engine
                    .mail_intake_failed(&self.source_id, &error.to_string())
                    .await?;
                return Ok(PollReport {
                    failed: true,
                    ..PollReport::default()
                });
            }
        };
        let read = batch.mails.len();
        let floor = state.floor_ms;
        let mut mails: Vec<Mail> = batch
            .mails
            .into_iter()
            .filter(|mail| millis(mail.received_at) >= floor)
            .collect();
        mails.sort_by_key(Mail::position);
        let entries = mails
            .iter()
            .map(|mail| IntakeEntry {
                message_id: mail.message_id.clone(),
                position: mail.position(),
                received_at_ms: millis(mail.received_at),
                digest: digest(mail),
            })
            .collect();
        let recorded = self
            .engine
            .mail_intake_record(
                &self.source_id,
                entries,
                batch.baseline.as_ref().map(baseline_to),
            )
            .await?;
        let mut screened = 0;
        let mut filter_failed = false;
        if let Some(filter) = &self.filter {
            let awaiting = self
                .engine
                .mail_intake_begin(&self.source_id, self.kind, self.backfill)
                .await?
                .awaiting;
            let mut verdicts = Vec::new();
            // Only a message read with the content it was recorded with: one whose content
            // changed under its id stays awaiting (a conflict the owner sees), and so does the
            // cursor before it.
            let mut failure = None;
            for mail in &mails {
                let digest = digest(mail);
                if !awaiting
                    .iter()
                    .any(|a| a.message_id == mail.message_id && a.digest == digest)
                {
                    continue;
                }
                match filter.screen(mail).await {
                    Ok(verdict) => verdicts.push((mail.message_id.clone(), verdict)),
                    Err(why) => {
                        // No verdict is ever guessed: this message and the rest wait for the
                        // next poll, which screens them again.
                        failure = Some(why);
                        break;
                    }
                }
            }
            screened = verdicts.len();
            self.engine
                .mail_intake_screened(&self.source_id, verdicts)
                .await?;
            if let Some(FilterFailure(why)) = failure {
                filter_failed = true;
                self.engine
                    .mail_intake_failed(&self.source_id, &format!("mail filter: {why}"))
                    .await?;
            }
        }
        let mut extracted = 0;
        let mut invoices = 0;
        let mut receipts = 0;
        let mut extract_failed = false;
        if let (Some(extractor), false) = (&self.extractor, filter_failed) {
            let extracting = self
                .engine
                .mail_intake_begin(&self.source_id, self.kind, self.backfill)
                .await?
                .extracting;
            let mut failure = None;
            for mail in &mails {
                let digest = digest(mail);
                // Only a clean message read with the content it was screened with.
                if !extracting
                    .iter()
                    .any(|a| a.message_id == mail.message_id && a.digest == digest)
                {
                    continue;
                }
                let invoice = match extractor.extract(mail).await {
                    Ok(invoice) => invoice,
                    Err(why) => {
                        failure = Some(why);
                        break;
                    }
                };
                let received = mail
                    .received_at
                    .to_offset(time::UtcOffset::UTC)
                    .replace_nanosecond(0)
                    .unwrap_or(mail.received_at)
                    .format(&Rfc3339)
                    .unwrap_or_default();
                match self
                    .engine
                    .mail_extracted(
                        &self.source_id,
                        &mail.message_id,
                        &received,
                        invoice.as_ref(),
                    )
                    .await
                {
                    Ok(assistant_engine::Extracted::Recorded { admission_id }) => {
                        extracted += 1;
                        if admission_id.is_some() {
                            match invoice {
                                Some(assistant_engine::mail_events::ExtractedMail::Receipt(_)) => {
                                    receipts += 1
                                }
                                _ => invoices += 1,
                            }
                        }
                    }
                    Ok(assistant_engine::Extracted::NotPending) => {}
                    Ok(assistant_engine::Extracted::Conflict) => {
                        failure = Some(FilterFailure(
                            "a mail event of this message was admitted with other fields",
                        ));
                        break;
                    }
                    Err(assistant_engine::EngineError::Invalid(_)) => {
                        failure = Some(FilterFailure("the extraction model answered invalidly"));
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
            if invoices + receipts > 0
                && let Err(error) = self.engine.drain_runs().await
            {
                tracing::error!(%error, "mail intake: draining mail runs failed; they stay queued");
            }
            if let Some(FilterFailure(why)) = failure {
                extract_failed = true;
                self.engine
                    .mail_intake_failed(&self.source_id, &format!("mail extractor: {why}"))
                    .await?;
            }
        }
        if !filter_failed && !extract_failed {
            self.engine.mail_intake_succeeded(&self.source_id).await?;
        }
        let awaiting = self
            .engine
            .mail_intake_counts(&self.source_id)?
            .map_or(0, |c| usize::try_from(c.awaiting_filter).unwrap_or(0));
        Ok(PollReport {
            failed: false,
            read,
            before_floor: read - mails.len(),
            new: recorded.new,
            duplicates: recorded.duplicates,
            conflicts: recorded.conflicts,
            screened,
            awaiting,
            filter_failed,
            extracted,
            invoices,
            receipts,
            extract_failed,
        })
    }
}

fn millis(at: OffsetDateTime) -> i64 {
    i64::try_from(at.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

/// The digest the ledger keeps of a message: its sender, subject, body and time, never stored.
fn digest(mail: &Mail) -> String {
    let content = json!({
        "from": mail.sender, "subject": mail.subject, "body": mail.body,
        "received_at": mail.received_at.format(&Rfc3339).unwrap_or_default(),
    });
    hex::encode(sha2::Sha256::digest(content.to_string().as_bytes()))
}

fn baseline_to(baseline: &Baseline) -> String {
    json!({
        "start": baseline.start.format(&Rfc3339).unwrap_or_default(),
        "checked_at": baseline.checked_at.format(&Rfc3339).unwrap_or_default(),
        "older_count": baseline.older_count,
    })
    .to_string()
}

fn baseline_from(text: &str) -> Option<Baseline> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(Baseline {
        start: OffsetDateTime::parse(value["start"].as_str()?, &Rfc3339).ok()?,
        checked_at: OffsetDateTime::parse(value["checked_at"].as_str()?, &Rfc3339).ok()?,
        older_count: usize::try_from(value["older_count"].as_u64()?).ok()?,
    })
}
