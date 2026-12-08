//! The daily mail digest: one pass ([`tick`]) reads the mailbox, analyses new mail, composes the
//! day's digest once it is due and delivers what is not yet delivered. Every step reads its
//! state from the work store, so a pass after a restart continues where the last one stopped,
//! and the clock is a parameter, so a pass can be replayed at any time.
//!
//! Catch-up: only the current local day's digest is composed. After a downtime spanning several
//! days, the missed days get no digest; their mail goes into the next one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::host::{Assistant, ObservationKind};
use crate::mail::{History, MailError, MailSource};
use crate::settings::Settings;
use crate::store::{DigestLine, StoreError, WorkStore};

/// The routine's name in the work store and in delivered file names.
pub const DAILY: &str = "daily";

#[derive(Debug, thiserror::Error)]
pub enum RoutineError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("workflow bridge: {0}")]
    Workflow(String),
    #[error("cannot deliver to {path}: {source}")]
    Deliver {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("digest schedule is outside the supported time range")]
    TimeRange,
}

/// What one pass did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TickReport {
    pub now: String,
    pub local_day: String,
    pub source: String,
    /// `ok` or `unchecked`.
    pub source_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_error: Option<String>,
    pub admitted: usize,
    pub analysed: usize,
    pub analysis_failures: Vec<String>,
    pub workflow: crate::workflow::bridge::BridgeReport,
    pub digest_due: bool,
    pub digest_composed: bool,
    pub delivered: Vec<String>,
}

/// The local day of `now` and whether its digest time has passed.
pub fn schedule(settings: &Settings, now: OffsetDateTime) -> Result<(String, bool), RoutineError> {
    let timestamp = jiff::Timestamp::new(
        now.unix_timestamp(),
        i32::try_from(now.nanosecond()).expect("nanoseconds fit"),
    )
    .map_err(|_| RoutineError::TimeRange)?;
    let local = settings.time_zone.to_datetime(timestamp);
    let civil = local.date().at(
        settings.digest_at.hour() as i8,
        settings.digest_at.minute() as i8,
        0,
        0,
    );
    // Compatible chooses the earlier occurrence of a fold and moves a gap forward by its size.
    let due = settings
        .time_zone
        .to_ambiguous_timestamp(civil)
        .compatible()
        .map_err(|_| RoutineError::TimeRange)?;
    Ok((local.date().to_string(), timestamp >= due))
}

/// One pass of the routine at `now`.
pub async fn tick(
    assistant: &Assistant,
    store: &mut WorkStore,
    settings: &Settings,
    mailbox: Result<&dyn MailSource, &MailError>,
    now: OffsetDateTime,
    model: Option<&str>,
    timeout: Duration,
) -> Result<TickReport, RoutineError> {
    let source = settings.mailbox_name.as_str();
    let mut report = TickReport {
        now: now.format(&Rfc3339).unwrap_or_default(),
        source: source.to_owned(),
        ..TickReport::default()
    };

    // 1. Read: admission, cursor and health in one transaction, or a recorded failure.
    let cursor = store.cursor(source)?;
    let prefix = mailbox.ok().and_then(MailSource::reconciliation_scope);
    let history = if let Some(prefix) = &prefix {
        History {
            baseline: store.mail_baseline(source, prefix)?,
            admitted_dates: store.scoped_mail_dates(source, prefix)?,
        }
    } else {
        History::default()
    };
    let read = match mailbox {
        Ok(mailbox) => mailbox
            .read(cursor.as_deref(), now, &history)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    match read {
        Ok(batch) => {
            let window = prefix.as_deref().zip(batch.baseline);
            report.admitted = store.admit_with_window(source, &batch.mails, now, window)?;
            report.source_status = "ok".into();
        }
        Err(error) => {
            tracing::warn!(source, %error, "mailbox read failed");
            store.source_failed(source, &error, now)?;
            report.source_status = "unchecked".into();
            report.source_error = Some(error);
        }
    }

    // Workflow processing uses admitted mail, not digest analysis status.
    report.workflow = crate::workflow::bridge::run(
        assistant.dirs(),
        store,
        now,
        &settings.time_zone,
        model,
        timeout,
    )
    .await
    .map_err(|error| RoutineError::Workflow(error.to_string()))?;

    // 2. Analyse: each mail once, as an external observation, with no tool.
    for pending in store.pending()? {
        let id = pending.mail.message_id.clone();
        let prompt = crate::facts::prompt(&pending.mail);
        let outcome = assistant
            .observe(ObservationKind::Mail, &prompt, model, timeout)
            .await;
        // A bad answer counts against the mail; a model that cannot be reached (no model
        // configured, provider down, timeout) does not, and stops this pass's analyses: the mail
        // waits for the next pass rather than being given up.
        let unavailable = match outcome {
            Ok(reply) if reply.outcome == "done" => {
                match crate::facts::parse(&reply.text) {
                    Ok(facts) => {
                        let session = reply.session_id.to_string();
                        store.processed(&pending.source, &id, &facts, &session, now)?;
                        report.analysed += 1;
                    }
                    Err(error) => {
                        tracing::warn!(message_id = %id, %error, "mail analysis rejected");
                        store.attempt_failed(&pending.source, &id, &error)?;
                        report.analysis_failures.push(format!("{id}: {error}"));
                    }
                }
                None
            }
            Ok(reply) => Some(format!("the turn ended with '{}'", reply.outcome)),
            Err(error) => Some(error.to_string()),
        };
        if let Some(error) = unavailable {
            tracing::warn!(message_id = %id, %error, "model unavailable");
            store.note_error(&pending.source, &id, &error)?;
            report.analysis_failures.push(format!("{id}: {error}"));
            break;
        }
    }

    // 3. Compose the day's digest once it is due.
    let (day, due) = schedule(settings, now)?;
    report.local_day = day.clone();
    report.digest_due = due;
    if due {
        let health = store.health(source)?;
        report.digest_composed = store.compose_digest(DAILY, &day, now, |lines, waiting| {
            compose(source, &day, health.as_ref(), lines, waiting)
        })?;
    }

    // 4. Deliver what is composed and not yet delivered.
    for digest in store.undelivered()? {
        let reference = deliver(&settings.outbox, &digest.routine, &digest.day, &digest.body)?;
        store.delivered(&digest.routine, &digest.day, &reference, now)?;
        report.delivered.push(reference);
    }
    Ok(report)
}

/// The digest text. A source that could not be read says so: its silence is not an empty
/// mailbox.
fn compose(
    source: &str,
    day: &str,
    health: Option<&crate::store::Health>,
    lines: &[DigestLine],
    waiting: usize,
) -> String {
    let mut out = format!("# Daily digest, {day}\n\n## Sources\n\n");
    match health {
        Some(h) if h.ok => out.push_str(&format!("- {source}: checked at {}\n", h.checked_at)),
        Some(h) => out.push_str(&format!(
            "- {source}: NOT CHECKED (last attempt {}: {}). Last successful check: {}. \
Mail may be waiting there that this digest cannot show.\n",
            h.checked_at,
            h.error.as_deref().unwrap_or("unknown error"),
            h.last_ok_at.as_deref().unwrap_or("never"),
        )),
        None => out.push_str(&format!("- {source}: NOT CHECKED (never read)\n")),
    }
    out.push_str("\n## Mail\n\n");
    if lines.is_empty() {
        if waiting > 0 {
            out.push_str("Nothing analysed yet.\n");
        } else if health.is_some_and(|h| h.ok) {
            out.push_str("No new mail.\n");
        } else {
            out.push_str("Nothing to report from the mail that could be read.\n");
        }
    }
    for line in lines {
        match &line.facts {
            Some((category, summary, action, due)) => {
                out.push_str(&format!("- [{category}] {summary}"));
                if *action {
                    out.push_str(" (action needed");
                    if let Some(due) = due {
                        out.push_str(&format!(", due {due}"));
                    }
                    out.push(')');
                }
                out.push_str(&format!(" (from {}: {})\n", line.sender, line.subject));
            }
            None => out.push_str(&format!(
                "- Could not be analysed: {} (from {})\n",
                line.subject, line.sender
            )),
        }
    }
    if waiting > 0 {
        out.push_str(&format!(
            "\n{waiting} mail not analysed yet (the model could not be reached, or it is \
still to be tried); it will be in a later digest.\n"
        ));
    }
    out
}

/// The local delivery adapter: writes `<outbox>/<routine>-<day>.md`. The file name is the
/// idempotency key: delivering the same digest again rewrites the same file with the same
/// text, so a crash between writing and recording the delivery yields no second digest. This is
/// exactly-once for this local file only; a remote adapter has to track ambiguous sends itself.
pub fn deliver(
    outbox: &Path,
    routine: &str,
    day: &str,
    body: &str,
) -> Result<String, RoutineError> {
    let err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| RoutineError::Deliver { path, source }
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(outbox).map_err(err(outbox))?;
    let path = outbox.join(format!("{routine}-{day}.md"));
    if std::fs::read_to_string(&path).is_ok_and(|existing| existing == body) {
        return Ok(path.display().to_string());
    }
    let partial = outbox.join(format!(".{routine}-{day}.md.partial"));
    std::fs::write(&partial, body).map_err(err(&partial))?;
    std::fs::rename(&partial, &path).map_err(err(&path))?;
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(year: i32, month: u8, day: u8, hour: u8, minute: u8) -> time::OffsetDateTime {
        time::Date::from_calendar_date(year, month.try_into().unwrap(), day)
            .unwrap()
            .with_hms(hour, minute, 0)
            .unwrap()
            .assume_utc()
    }

    #[test]
    fn the_local_day_and_time_decide_whether_the_digest_is_due() {
        let settings = Settings {
            mailbox_name: "f".into(),
            mailbox_dir: "/m".into(),
            thunderbird: None,
            digest_at: time::Time::from_hms(7, 30, 0).unwrap(),
            time_zone: jiff::tz::TimeZone::fixed(jiff::tz::offset(1)),
            outbox: "/o".into(),
            telegram: None,
            telegram_api_base: None,
        };
        assert_eq!(
            schedule(&settings, utc(2026, 12, 1, 6, 29)).unwrap(),
            ("2026-12-01".into(), false)
        );
        assert_eq!(
            schedule(&settings, utc(2026, 12, 1, 6, 30)).unwrap(),
            ("2026-12-01".into(), true)
        );
        // 23:30 UTC is already the next local day.
        assert_eq!(
            schedule(&settings, utc(2026, 12, 1, 23, 30)).unwrap(),
            ("2026-12-02".into(), false)
        );
    }

    #[test]
    fn paris_gap_moves_forward_and_fold_fires_at_earlier_occurrence() {
        let settings = Settings {
            mailbox_name: "f".into(),
            mailbox_dir: "/m".into(),
            thunderbird: None,
            digest_at: time::Time::from_hms(2, 30, 0).unwrap(),
            time_zone: jiff::tz::TimeZone::get("Europe/Paris").unwrap(),
            outbox: "/o".into(),
            telegram: None,
            telegram_api_base: None,
        };
        // March 29: 02:30 does not exist; compatible shifts it to 03:30 CEST.
        assert_eq!(
            schedule(&settings, utc(2026, 3, 29, 1, 29)).unwrap(),
            ("2026-03-29".into(), false)
        );
        assert_eq!(
            schedule(&settings, utc(2026, 3, 29, 1, 30)).unwrap(),
            ("2026-03-29".into(), true)
        );
        // October 25: the first 02:30 is at 00:30 UTC; the second is 01:30 UTC.
        for (now, expected) in [
            (utc(2026, 10, 25, 0, 29), false),
            (utc(2026, 10, 25, 0, 30), true),
            (utc(2026, 10, 25, 1, 0), true),
            (utc(2026, 10, 25, 1, 30), true),
        ] {
            assert_eq!(
                schedule(&settings, now).unwrap(),
                ("2026-10-25".into(), expected)
            );
        }
        assert!(matches!(
            schedule(&settings, utc(-9999, 1, 1, 0, 0)),
            Err(RoutineError::TimeRange)
        ));
    }

    #[test]
    fn an_unread_source_is_not_reported_as_empty() {
        let unchecked = crate::store::Health {
            ok: false,
            checked_at: "t".into(),
            last_ok_at: None,
            error: Some("gone".into()),
        };
        let text = compose("box", "2026-12-01", Some(&unchecked), &[], 0);
        assert!(text.contains("NOT CHECKED"), "{text}");
        assert!(!text.contains("No new mail"), "{text}");
        // Mail admitted but not analysed is not "no new mail" either.
        let checked = crate::store::Health {
            ok: true,
            error: None,
            ..unchecked
        };
        let text = compose("box", "2026-12-01", Some(&checked), &[], 2);
        assert!(!text.contains("No new mail"), "{text}");
        assert!(text.contains("2 mail not analysed yet"), "{text}");
    }

    #[test]
    fn local_delivery_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let a = deliver(dir.path(), DAILY, "2026-12-01", "hello").unwrap();
        let b = deliver(dir.path(), DAILY, "2026-12-01", "hello").unwrap();
        assert_eq!(a, b);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
