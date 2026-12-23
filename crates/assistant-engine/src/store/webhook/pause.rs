//! The owner's pause and resume of any workflow: what a preview shows, the key that signs it,
//! and the transition its confirmation applies. A webhook workflow's binding and the home's
//! source facts appear in its preview only; other workflows carry neither.
//!
//! A preview is one read transaction's facts about the workflow, its subscription, persona,
//! source, pause control and runs not finished, signed with HMAC-SHA256 under a key drawn at
//! random when the engine opens and never stored, shown or logged. A confirmation reads the same
//! facts again inside the writer transaction (`BEGIN IMMEDIATE`) and applies the transition only
//! when the signature still verifies over them, so it is stale when an observed fact differs:
//!
//! - monotone counters catch every write of their kind, even one undone since: the control's
//!   revision (pause, resume), its admission watermark (admissions while paused), the latest
//!   admission sequence of the workflow's runs (any admission, paused or not, even of a run
//!   finished since), each listed run's claim generation (new claims),
//!   and the source's generation (replacement; a stopped source never becomes active again);
//! - other facts are compared as read: workflow state, mode and active version with its hash,
//!   subscriptions and binding, persona existence, state and version, source state, target and
//!   approval, run states and cancellations, counts. A requeued run changes class. A change undone before the confirmation
//!   is not seen: a persona paused then enabled again, or a workflow disabled then enabled
//!   again, at the same version, leaves the preview valid.
//!
//! A token signed for another workflow, another action, by an engine opened before a restart,
//! or before an earlier transition of the same revision never verifies.
//!
//! Neither transition deletes, releases, re-pins or restarts a run, re-enables a source, or
//! changes a persona. Nothing here reads the clock: a claim whose lease expired without a write
//! is shown as started, which may continue or be recovered, never as finished. A confirmation
//! says what was true when it committed, not what will be: the checks the engine already makes
//! at its own boundaries (claim barrier, grants, cancellation, effect recovery) still apply when
//! runs proceed, and rights, resources and models may change in between. This module adds no
//! such check and removes none.
//!
//! The facts hold identifiers, versions, states and counts only: never the source's verifier,
//! an event's sender id, payload or evidence, a run's inputs or an effect's content. A preview's
//! token is masked from its `Debug` output.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use assistant_api::web::CapHit;
use assistant_core::time::cron::policy_name;
use assistant_core::time::schedule::CatchUp;
use assistant_core::time::zone::{self, DEFAULT_ZONE, Resolved, Zone};
use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use sha2::Sha256;
use time::OffsetDateTime;

use super::{PAUSED_BACKLOG_LIMIT, approved, configuration};
use crate::store::clock::pending_clock_in;
use crate::store::cron::{due_cron, pending_cron_in};
use crate::store::{Store, StoreError};
use crate::webhook::{KIND, KIND_VERSION, SOURCE, SourceState};

/// The sentence a pause preview shows for a workflow woken by the home's webhook source.
const WEBHOOK_SENTENCE: &str = "Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées (en file, retenues, en cours et en attente). Au-delà, l’expéditeur reçoit un refus temporaire.";

/// How many runs of the workflow not yet finished a transition accepts: the paused admission's
/// own bound. Above it, both transitions are refused and every run is kept as it is.
pub(crate) const TRANSITION_LIMIT: i64 = PAUSED_BACKLOG_LIMIT;

/// The bytes of a preview token: an HMAC-SHA256 tag.
pub(crate) const TOKEN_BYTES: usize = 32;

/// Separates these signatures from any other use of the same key.
const DOMAIN: &str = "withnav.assistant.workflow-pause.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PauseAction {
    Pause,
    Resume,
}

impl PauseAction {
    fn tag(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
        }
    }
}

/// The workflow row and the content hash of its active version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkflowFacts {
    pub(crate) id: String,
    pub(crate) state: String,
    pub(crate) mode: String,
    pub(crate) active_version: Option<i64>,
    pub(crate) definition_hash: Option<String>,
}

/// One subscription row of the workflow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SubscriptionFact {
    pub(crate) kind: String,
    pub(crate) kind_version: i64,
    pub(crate) conditional: bool,
}

/// The persona the workflow names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PersonaFacts {
    pub(crate) id: String,
    pub(crate) exists: bool,
    pub(crate) state: Option<String>,
    pub(crate) version: Option<i64>,
}

/// The home's webhook source as its row holds it, without its verifier.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SourceFacts {
    pub(crate) state: SourceState,
    pub(crate) generation: i64,
    /// The source was provisioned for this workflow.
    pub(crate) target_matches: bool,
    /// This workflow's active version names the source at its current generation.
    pub(crate) approved: bool,
}

/// The pause control row; an absent row reads as revision 0, watermark 0, not paused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ControlFacts {
    pub(crate) present: bool,
    pub(crate) paused: bool,
    pub(crate) revision: i64,
    pub(crate) watermark: i64,
}

/// What a run not finished is to a transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RunClass {
    /// Held without a version before any pause: no product path delivers it, and neither
    /// transition does. Counted, never released.
    LegacyHeld,
    /// Queued and not claimed: waits while paused, may start once resumed.
    Queued,
    /// Running or waiting: claimed before (or without) a pause; may continue, finish, or be
    /// recovered after its lease expires. Neither transition stops it.
    Started,
}

impl RunClass {
    fn tag(self) -> &'static str {
        match self {
            Self::LegacyHeld => "legacy_held",
            Self::Queued => "queued",
            Self::Started => "started",
        }
    }
}

/// One run of the workflow not finished. Its id is `event:{admission}:{workflow}` for an event's
/// run: the engine's admission number, never the sender's event id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RunFact {
    pub(crate) id: String,
    pub(crate) sequence: i64,
    pub(crate) version: Option<i64>,
    pub(crate) class: RunClass,
    pub(crate) cancel_requested: bool,
    pub(crate) claim_generation: i64,
    /// Started by an event of the home's webhook source.
    pub(crate) webhook: bool,
}

/// Exact counts of the workflow's runs not finished, whether or not they are listed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct RunCounts {
    pub(crate) total: i64,
    pub(crate) legacy_held: i64,
    pub(crate) queued: i64,
    pub(crate) started: i64,
    pub(crate) cancel_requested: i64,
}

/// Why a transition is refused now. Nothing is repaired: the owner sees why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Blocker {
    WorkflowMissing,
    /// Disabled or invalid.
    WorkflowNotEnabled,
    NoActiveVersion,
    /// Runs not finished pinned to another version than the active one.
    VersionDrift {
        runs: i64,
    },
    AlreadyPaused,
    NotPaused,
    /// Resume only: the persona is paused or missing, so the backlog could not start anyway.
    PersonaUnavailable,
    /// More runs not finished than a transition accepts; none was dropped to fit.
    BacklogOverLimit {
        total: i64,
        limit: i64,
    },
    /// The control's revision cannot advance far enough: a resume needs one more revision, and a
    /// pause that would take the last one is refused so a paused workflow can always resume.
    RevisionExhausted,
}

/// What the owner is told with a preview, transition allowed or not.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Warning {
    /// Runs already started may still call tools, cost money, finish or be recovered.
    StartedMayContinue { runs: i64 },
    /// Legacy held runs stay held: neither transition delivers them.
    LegacyHeldNotDelivered { runs: i64 },
    /// Pause: queued runs wait. Resume: they may start, each on its pinned version.
    QueuedRuns { runs: i64 },
    /// Runs whose cancellation was asked; the cancellation stays in force.
    CancelRequested { runs: i64 },
    /// The source is stopped: no new event arrives, and a resume does not re-enable it.
    SourceStopped,
    /// No source, or one at another generation or for another workflow: no new event arrives.
    SourceNotBound,
    /// Pause: the persona is paused or missing already.
    PersonaUnavailable,
    /// Not a promise about later: the engine's existing checks at their own boundaries still
    /// apply as runs proceed, and rights, resources and model availability may change.
    RuntimeChecksApply,
}

/// One read's facts, with what they mean for the asked transition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PauseSnapshot {
    pub(crate) action: PauseAction,
    pub(crate) workflow_id: String,
    pub(crate) workflow: Option<WorkflowFacts>,
    pub(crate) subscriptions: Vec<SubscriptionFact>,
    /// The source and generation the active version names, when it names one.
    pub(crate) binding: Option<(String, i64)>,
    pub(crate) persona: Option<PersonaFacts>,
    pub(crate) source: Option<SourceFacts>,
    pub(crate) control: ControlFacts,
    pub(crate) counts: RunCounts,
    /// The admission sequence of the workflow's latest run, finished or not: any new admission
    /// moves it, even one whose run finished before the confirmation, paused or not.
    pub(crate) last_admission: Option<i64>,
    /// Every run not finished, by admission order, when at most [`TRANSITION_LIMIT`]; empty above
    /// it (the counts stay exact).
    pub(crate) runs: Vec<RunFact>,
    /// One French sentence per trigger of this workflow, saying what pausing it does; on a
    /// resume preview, the sentence saying how many cron occurrences the daily cap skips when
    /// it cuts, if any.
    pub(crate) sentences: Vec<String>,
    /// Resume only: the overdue one-shot clock instant that will run once, as the approved
    /// version wrote it.
    pub(crate) clock_once: Option<String>,
    /// Resume only: the cron occurrence instants the next scan would admit, oldest first, in
    /// UTC RFC 3339.
    pub(crate) cron_occurrences: Vec<String>,
    /// Resume only: how many of those occurrences the daily cap will skip.
    pub(crate) cron_skipped: i64,
    pub(crate) limit: i64,
    pub(crate) blockers: Vec<Blocker>,
    pub(crate) warnings: Vec<Warning>,
}

/// A snapshot and, when the transition is allowed, the token that confirms exactly it.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct PausePreview {
    pub(crate) snapshot: PauseSnapshot,
    /// Lowercase hex of the tag; absent when a blocker refuses the transition.
    pub(crate) token: Option<String>,
}

impl fmt::Debug for PausePreview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PausePreview")
            .field("snapshot", &self.snapshot)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// What a confirmation came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Confirmed {
    /// Committed at this revision.
    Applied { revision: i64 },
    /// The token does not confirm the facts read now: nothing written; the fresh preview. A
    /// preview whose facts now refuse the transition is stale too: a token is only issued
    /// without blockers, and blockers derive from the signed facts, so the fresh preview carries
    /// them and no token.
    Stale(Box<PausePreview>),
}

/// Fills a buffer with random bytes: [`getrandom::getrandom`] outside tests.
pub(crate) type Random = fn(&mut [u8]) -> Result<(), getrandom::Error>;

/// The secret that signs previews: random per opened engine, shared by its clones, never
/// persisted, so a restart invalidates every token issued before it.
pub(crate) struct PauseKey([u8; 32]);

impl fmt::Debug for PauseKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PauseKey(..)")
    }
}

impl PauseKey {
    /// A fresh key from `random`, the operating system's source outside tests; `None` when it
    /// fails, never a fixed or partial key.
    pub(crate) fn generate(random: Random) -> Option<Self> {
        let mut key = [0u8; 32];
        random(&mut key).ok()?;
        Some(Self(key))
    }

    fn mac(&self, snapshot: &PauseSnapshot) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.0)
            .expect("HMAC accepts a key of any length");
        mac.update(&canonical(snapshot));
        mac
    }

    fn sign(&self, snapshot: &PauseSnapshot) -> String {
        hex(&self.mac(snapshot).finalize().into_bytes())
    }

    /// Whether `tag` signs exactly these facts; compared in constant time by the `hmac` crate.
    fn verifies(&self, snapshot: &PauseSnapshot, tag: &[u8; TOKEN_BYTES]) -> bool {
        self.mac(snapshot).verify_slice(tag).is_ok()
    }
}

/// The tag a token encodes: exactly 64 lowercase hex digits, nothing else.
pub(crate) fn parse_token(token: &str) -> Option<[u8; TOKEN_BYTES]> {
    let bytes = token.as_bytes();
    if bytes.len() != TOKEN_BYTES * 2 {
        return None;
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut tag = [0u8; TOKEN_BYTES];
    let (pairs, _) = bytes.as_chunks::<2>();
    for (out, pair) in tag.iter_mut().zip(pairs) {
        *out = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(tag)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        text.push(char::from(DIGITS[usize::from(b >> 4)]));
        text.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    text
}

/// Length-prefixed, tagged encoding of every fact the transition depends on, in a fixed order,
/// so two different snapshots never encode alike. Blockers and warnings are derived from these
/// facts and are not encoded.
fn canonical(s: &PauseSnapshot) -> Vec<u8> {
    let mut out = Vec::with_capacity(256 + s.runs.len() * 64);
    let text = |out: &mut Vec<u8>, value: &str| {
        out.extend_from_slice(&(value.len() as u64).to_be_bytes());
        out.extend_from_slice(value.as_bytes());
    };
    let int = |out: &mut Vec<u8>, value: i64| out.extend_from_slice(&value.to_be_bytes());
    let flag = |out: &mut Vec<u8>, value: bool| out.push(u8::from(value));
    let opt_int = |out: &mut Vec<u8>, value: Option<i64>| match value {
        None => out.push(0),
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_be_bytes());
        }
    };
    text(&mut out, DOMAIN);
    text(&mut out, s.action.tag());
    text(&mut out, &s.workflow_id);
    match &s.workflow {
        None => out.push(0),
        Some(w) => {
            out.push(1);
            text(&mut out, &w.id);
            text(&mut out, &w.state);
            text(&mut out, &w.mode);
            opt_int(&mut out, w.active_version);
            match &w.definition_hash {
                None => out.push(0),
                Some(hash) => {
                    out.push(1);
                    text(&mut out, hash);
                }
            }
        }
    }
    int(
        &mut out,
        i64::try_from(s.subscriptions.len()).unwrap_or(i64::MAX),
    );
    for sub in &s.subscriptions {
        text(&mut out, &sub.kind);
        int(&mut out, sub.kind_version);
        flag(&mut out, sub.conditional);
    }
    match &s.binding {
        None => out.push(0),
        Some((source, generation)) => {
            out.push(1);
            text(&mut out, source);
            int(&mut out, *generation);
        }
    }
    match &s.persona {
        None => out.push(0),
        Some(p) => {
            out.push(1);
            text(&mut out, &p.id);
            flag(&mut out, p.exists);
            match &p.state {
                None => out.push(0),
                Some(state) => {
                    out.push(1);
                    text(&mut out, state);
                }
            }
            opt_int(&mut out, p.version);
        }
    }
    match &s.source {
        None => out.push(0),
        Some(source) => {
            out.push(1);
            text(&mut out, source.state.as_str());
            int(&mut out, source.generation);
            flag(&mut out, source.target_matches);
            flag(&mut out, source.approved);
        }
    }
    flag(&mut out, s.control.present);
    flag(&mut out, s.control.paused);
    int(&mut out, s.control.revision);
    int(&mut out, s.control.watermark);
    for count in [
        s.counts.total,
        s.counts.legacy_held,
        s.counts.queued,
        s.counts.started,
        s.counts.cancel_requested,
        s.limit,
    ] {
        int(&mut out, count);
    }
    opt_int(&mut out, s.last_admission);
    int(&mut out, i64::try_from(s.runs.len()).unwrap_or(i64::MAX));
    for run in &s.runs {
        text(&mut out, &run.id);
        int(&mut out, run.sequence);
        opt_int(&mut out, run.version);
        text(&mut out, run.class.tag());
        flag(&mut out, run.cancel_requested);
        int(&mut out, run.claim_generation);
        flag(&mut out, run.webhook);
    }
    int(
        &mut out,
        i64::try_from(s.sentences.len()).unwrap_or(i64::MAX),
    );
    for sentence in &s.sentences {
        text(&mut out, sentence);
    }
    match &s.clock_once {
        None => out.push(0),
        Some(at) => {
            out.push(1);
            text(&mut out, at);
        }
    }
    int(
        &mut out,
        i64::try_from(s.cron_occurrences.len()).unwrap_or(i64::MAX),
    );
    for occurrence in &s.cron_occurrences {
        text(&mut out, occurrence);
    }
    int(&mut out, s.cron_skipped);
    out
}

fn workflow_facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<WorkflowFacts>> {
    tx.query_row(
        "SELECT w.id, w.state, w.mode, w.active_version, v.content_hash FROM workflow w
           LEFT JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
             AND v.version=w.active_version
         WHERE w.id=?1",
        [workflow],
        |r| {
            Ok(WorkflowFacts {
                id: r.get(0)?,
                state: r.get(1)?,
                mode: r.get(2)?,
                active_version: r.get(3)?,
                definition_hash: r.get(4)?,
            })
        },
    )
    .optional()
}

/// The source and generation the active version's definition names, read as JSON here.
fn binding(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<(String, i64)>> {
    let definition: Option<String> = tx
        .query_row(
            "SELECT v.definition FROM workflow w
               JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                 AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| r.get(0),
        )
        .optional()?;
    Ok(definition
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| assistant_core::definitions::validator::webhook_binding(&value)))
}

fn subscriptions(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Vec<SubscriptionFact>> {
    let mut statement = tx.prepare(
        "SELECT kind, kind_version, condition IS NOT NULL FROM subscription
         WHERE workflow_id=?1 ORDER BY kind, kind_version",
    )?;
    statement
        .query_map([workflow], |r| {
            Ok(SubscriptionFact {
                kind: r.get(0)?,
                kind_version: r.get(1)?,
                conditional: r.get(2)?,
            })
        })?
        .collect()
}

fn persona_facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<PersonaFacts>> {
    tx.query_row(
        "SELECT w.persona_id, p.id IS NOT NULL, p.state, p.active_version
         FROM workflow w LEFT JOIN persona p ON p.id=w.persona_id
         WHERE w.id=?1 AND w.persona_id IS NOT NULL",
        [workflow],
        |r| {
            Ok(PersonaFacts {
                id: r.get(0)?,
                exists: r.get(1)?,
                state: r.get(2)?,
                version: r.get(3)?,
            })
        },
    )
    .optional()
}

fn source_facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<SourceFacts>> {
    let Some(configuration) = configuration(tx)? else {
        return Ok(None);
    };
    Ok(Some(SourceFacts {
        state: configuration.state,
        generation: configuration.generation,
        target_matches: configuration.workflow == workflow,
        approved: approved(tx, workflow, configuration.generation)?,
    }))
}

/// Whether `workflow` is under the pause barrier: its control row reads paused. Every writer
/// transaction that admits a trigger's work or advances a schedule reads this one predicate.
pub(crate) fn paused(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_pause_control WHERE workflow_id=?1 AND paused=1)",
        [workflow],
        |r| r.get(0),
    )
}

/// The stable reason a trigger gives when the workflow's daily run cap is reached.
pub(crate) const RUNS_PER_DAY_REACHED: &str = "runs_per_day_reached";

/// The active version's `limits.runs_per_day`, when it sets one.
fn cap_of(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<i64>> {
    let cap: Option<Option<i64>> = tx
        .query_row(
            "SELECT CASE WHEN json_valid(v.definition) THEN
                    json_extract(v.definition,'$.limits.runs_per_day')
                  END
             FROM workflow w
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
               AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| r.get(0),
        )
        .optional()?;
    Ok(cap.flatten().filter(|n| *n > 0))
}

/// Where `engine.db` keeps the owner's zone, for the transactions that count a day.
const OWNER: &str = "owner";
const TIMEZONE: &str = "timezone";

pub(in crate::store) fn owner_zone_name(tx: &Transaction<'_>) -> rusqlite::Result<Option<String>> {
    tx.query_row(
        "SELECT value FROM kv_entry WHERE owner_kind=?1 AND owner_id='' AND key=?2",
        [OWNER, TIMEZONE],
        |r| r.get(0),
    )
    .optional()
}

impl Store {
    pub(crate) fn owner_zone_name(&self) -> Result<Option<String>, StoreError> {
        self.read(owner_zone_name)
    }

    /// Keeps the owner's zone, and moves in the same transaction what is due at an hour of it.
    pub(crate) async fn save_owner_zone(
        &self,
        name: &'static str,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            // The same zone, set again at each start, moves nothing.
            if owner_zone_name(tx)?.as_deref().unwrap_or(DEFAULT_ZONE) != name {
                crate::store::missions::rezone_meetings(tx, name, now)?;
            }
            tx.execute(
                "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
                 VALUES (?1,'',?2,length(?3),?3)
                 ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
                 SET size=excluded.size, value=excluded.value",
                [OWNER, TIMEZONE, name],
            )?;
            Ok(())
        })
        .await
    }
}

/// The bounds of the owner's local day holding `now_ms`, and its date.
fn day_bounds(tx: &Transaction<'_>, now_ms: i64) -> rusqlite::Result<(i64, i64, String)> {
    let invalid = || rusqlite::Error::InvalidQuery;
    let instant = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
        .map_err(|_| invalid())?;
    let name = owner_zone_name(tx)?.unwrap_or_else(|| DEFAULT_ZONE.to_owned());
    let (_, zone): (_, &dyn Zone) = zone::named_zone(&name).ok_or_else(invalid)?;
    let local = zone::to_local(instant, zone).map_err(|_| invalid())?;
    let date = local.date();
    let next = date.next_day().ok_or_else(invalid)?;
    let midnight =
        |date: time::Date| match zone::resolve(date.with_time(time::Time::MIDNIGHT), zone) {
            Ok(Resolved::One(at) | Resolved::Twice(at, _)) => Ok(at),
            Ok(Resolved::Skipped { next }) => Ok(next),
            Err(_) => Err(invalid()),
        };
    let ms = |at: OffsetDateTime| -> rusqlite::Result<i64> {
        i64::try_from(at.unix_timestamp_nanos().div_euclid(1_000_000)).map_err(|_| invalid())
    };
    let day = format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    );
    Ok((ms(midnight(date)?)?, ms(midnight(next)?)?, day))
}

/// The workflow's cap and the runs it has already counted for the day of the owner, counting
/// runs whose event was received between its midnights.
fn cap_count(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<Option<(i64, i64)>> {
    let Some(cap) = cap_of(tx, workflow)? else {
        return Ok(None);
    };
    let (start, end, _) = day_bounds(tx, now_ms)?;
    let runs: i64 = tx.query_row(
        "SELECT count(*) FROM run r JOIN event e ON e.admission_id=r.event_admission_id
         WHERE r.workflow_id=?1 AND e.received>=?2 AND e.received<?3",
        params![workflow, start, end],
        |r| r.get(0),
    )?;
    Ok(Some((cap, runs)))
}

/// Whether `workflow` has reached `limits.runs_per_day` of its active version for the current
/// day of the owner, counting runs whose event was received between its midnights.
pub(crate) fn cap_reached(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    Ok(matches!(
        cap_count(tx, workflow, now_ms)?,
        Some((cap, runs)) if runs >= cap
    ))
}

/// How many more runs `workflow` may still admit today under its cap, when it sets one.
fn cap_remaining(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<Option<i64>> {
    Ok(cap_count(tx, workflow, now_ms)?.map(|(cap, runs)| (cap - runs).max(0)))
}

/// Records that `workflow`'s cap stopped something on the owner's day of `now_ms`, once per day,
/// for the alert line and its key.
pub(crate) fn record_cap_hit(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<()> {
    let Some(cap) = cap_of(tx, workflow)? else {
        return Ok(());
    };
    let (_, _, day) = day_bounds(tx, now_ms)?;
    let value = cap.to_string();
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('cap.hit',?1,?2,length(?3),?3)
         ON CONFLICT(owner_kind,owner_id,key) DO NOTHING",
        params![workflow, day, value],
    )?;
    Ok(())
}

/// Marks a one-shot clock instant of `workflow`'s `version` skipped, so the pending scan never
/// takes it on a later day.
pub(crate) fn record_clock_skip(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('clock.skip',?1,?2,1,'1')
         ON CONFLICT(owner_kind,owner_id,key) DO NOTHING",
        params![workflow, version.to_string()],
    )?;
    Ok(())
}

fn control_facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<ControlFacts> {
    Ok(tx
        .query_row(
            "SELECT paused, revision, admission_watermark FROM workflow_pause_control
             WHERE workflow_id=?1",
            [workflow],
            |r| {
                Ok(ControlFacts {
                    present: true,
                    paused: r.get::<_, i64>(0)? == 1,
                    revision: r.get(1)?,
                    watermark: r.get(2)?,
                })
            },
        )
        .optional()?
        .unwrap_or(ControlFacts {
            present: false,
            paused: false,
            revision: 0,
            watermark: 0,
        }))
}

const NOT_FINISHED: &str = "('held','queued','running','waiting')";

fn run_counts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<RunCounts> {
    tx.query_row(
        &format!(
            "SELECT count(*),
               count(*) FILTER (WHERE state='held'),
               count(*) FILTER (WHERE state='queued'),
               count(*) FILTER (WHERE state IN ('running','waiting')),
               count(*) FILTER (WHERE cancel_requested=1)
             FROM run WHERE workflow_id=?1 AND state IN {NOT_FINISHED}"
        ),
        [workflow],
        |r| {
            Ok(RunCounts {
                total: r.get(0)?,
                legacy_held: r.get(1)?,
                queued: r.get(2)?,
                started: r.get(3)?,
                cancel_requested: r.get(4)?,
            })
        },
    )
}

fn run_facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Vec<RunFact>> {
    let mut statement = tx.prepare(&format!(
        "SELECT r.id, r.admission_sequence, r.definition_version, r.state, r.cancel_requested,
           r.claim_generation, e.source_id IS ?2
         FROM run r LEFT JOIN event e ON e.admission_id=r.event_admission_id
         WHERE r.workflow_id=?1 AND r.state IN {NOT_FINISHED}
         ORDER BY r.admission_sequence, r.id"
    ))?;
    statement
        .query_map(params![workflow, SOURCE], |r| {
            let state: String = r.get(3)?;
            Ok(RunFact {
                id: r.get(0)?,
                sequence: r.get(1)?,
                version: r.get(2)?,
                class: match state.as_str() {
                    "held" => RunClass::LegacyHeld,
                    "queued" => RunClass::Queued,
                    _ => RunClass::Started,
                },
                cancel_requested: r.get::<_, i64>(4)? == 1,
                claim_generation: r.get(5)?,
                webhook: r.get(6)?,
            })
        })?
        .collect()
}

fn cron_catch_up(tx: &Transaction<'_>, workflow_id: &str) -> rusqlite::Result<Option<CatchUp>> {
    let definition: Option<String> = tx
        .query_row(
            "SELECT v.definition FROM workflow w
               JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                 AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(definition
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| assistant_core::definitions::validator::cron_schedule(&value))
        .map(|schedule| schedule.catch_up))
}

/// One French sentence describing what pausing does to `subscription`'s trigger.
fn pause_sentence(
    tx: &Transaction<'_>,
    workflow_id: &str,
    subscription: &SubscriptionFact,
) -> rusqlite::Result<Option<String>> {
    let kind = subscription.kind.as_str();
    let version = subscription.kind_version;
    let sentence = if kind == crate::notes::KIND && version == crate::notes::KIND_VERSION {
        "Une note envoyée pendant la pause sera refusée.".to_owned()
    } else if kind == crate::owner_done::KIND && version == crate::owner_done::KIND_VERSION {
        "Une clôture de tâche pendant la pause sera manquée et ne sera pas rejouée.".to_owned()
    } else if kind == crate::clock::KIND && version == crate::clock::KIND_VERSION {
        "L'échéance ponctuelle passée pendant la pause s'exécutera une fois à la reprise."
            .to_owned()
    } else if kind == crate::webhook::KIND && version == crate::webhook::KIND_VERSION {
        WEBHOOK_SENTENCE.to_owned()
    } else if kind == crate::cron::KIND && version == crate::cron::KIND_VERSION {
        let catch_up = cron_catch_up(tx, workflow_id)?.unwrap_or(CatchUp::One);
        let effect = match catch_up {
            CatchUp::One => "une seule exécution",
            CatchUp::Every => "chaque échéance manquée, dans la limite habituelle",
            CatchUp::Skip => "aucune",
        };
        format!(
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up ({} : {effect}).",
            policy_name(catch_up)
        )
    } else {
        return Ok(None);
    };
    Ok(Some(sentence))
}

/// The overdue one-shot clock instant this workflow would run once on resume, as the version
/// wrote it.
fn overdue_clock_once(
    tx: &Transaction<'_>,
    workflow_id: &str,
    cutoff: i64,
) -> rusqlite::Result<Option<String>> {
    Ok(pending_clock_in(tx, Some(workflow_id))?
        .into_iter()
        .find_map(|pending| {
            assistant_core::input::instant_ms(&pending.at)
                .filter(|due| *due <= cutoff)
                .map(|_| pending.at)
        }))
}

/// The cron occurrences the next scan at `cutoff` would admit for this workflow, through the
/// same computation the cron worker uses, trimmed to what the daily cap leaves room for, and how
/// many the cap will skip.
fn due_cron_occurrences(
    tx: &Transaction<'_>,
    workflow_id: &str,
    cutoff: i64,
    cron_handled: &Arc<Mutex<HashMap<(String, i64), i64>>>,
) -> rusqlite::Result<(Vec<String>, i64)> {
    let Some(pending) = pending_cron_in(tx, Some(workflow_id))?.into_iter().next() else {
        return Ok((Vec::new(), 0));
    };
    let remembered = cron_handled
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(pending.workflow.clone(), pending.version))
        .copied();
    let Some(computed) = due_cron(&pending, remembered, cutoff) else {
        return Ok((Vec::new(), 0));
    };
    let mut occurrences: Vec<String> = computed
        .due
        .runs
        .into_iter()
        .map(assistant_core::time::cron::occurrence_text)
        .collect();
    let Some(remaining) = cap_remaining(tx, workflow_id, cutoff)? else {
        return Ok((occurrences, 0));
    };
    let total = occurrences.len();
    let allowed = total.min(usize::try_from(remaining).unwrap_or(usize::MAX));
    occurrences.truncate(allowed);
    Ok((
        occurrences,
        i64::try_from(total - allowed).unwrap_or(i64::MAX),
    ))
}

/// Reads every fact the transition depends on, in the caller's transaction, and derives what
/// refuses it and what the owner must be told.
fn snapshot(
    tx: &Transaction<'_>,
    workflow_id: &str,
    action: PauseAction,
    cutoff: Option<i64>,
    cron_handled: &Arc<Mutex<HashMap<(String, i64), i64>>>,
) -> rusqlite::Result<PauseSnapshot> {
    let workflow = workflow_facts(tx, workflow_id)?;
    let subscriptions = subscriptions(tx, workflow_id)?;
    // Only a workflow subscribed to `webhook.wake@1` alone has a binding and depends on the
    // home's webhook source.
    let webhook = matches!(
        subscriptions.as_slice(),
        [sub] if sub.kind == KIND && sub.kind_version == KIND_VERSION
    );
    let binding = if webhook {
        binding(tx, workflow_id)?
    } else {
        None
    };
    let persona = persona_facts(tx, workflow_id)?;
    let source = if webhook {
        source_facts(tx, workflow_id)?
    } else {
        None
    };
    let control = control_facts(tx, workflow_id)?;
    let counts = run_counts(tx, workflow_id)?;
    let last_admission: Option<i64> = tx.query_row(
        "SELECT max(admission_sequence) FROM run WHERE workflow_id=?1",
        [workflow_id],
        |r| r.get(0),
    )?;
    let runs = if counts.total <= TRANSITION_LIMIT {
        run_facts(tx, workflow_id)?
    } else {
        Vec::new()
    };
    // Counted on every run, listed or not, so a backlog over the limit still names them.
    let drift: i64 = tx.query_row(
        &format!(
            "SELECT count(*) FILTER (WHERE r.state<>'held' AND r.definition_version IS NOT w.active_version)
             FROM run r JOIN workflow w ON w.id=r.workflow_id
             WHERE r.workflow_id=?1 AND r.state IN {NOT_FINISHED}"
        ),
        [workflow_id],
        |r| r.get(0),
    )?;

    let mut blockers = Vec::new();
    match &workflow {
        None => blockers.push(Blocker::WorkflowMissing),
        Some(w) => {
            if w.state != "enabled" {
                blockers.push(Blocker::WorkflowNotEnabled);
            }
            if w.active_version.is_none() || w.definition_hash.is_none() {
                blockers.push(Blocker::NoActiveVersion);
            }
        }
    }
    if drift > 0 {
        blockers.push(Blocker::VersionDrift { runs: drift });
    }
    let persona_available = persona
        .as_ref()
        .is_none_or(|p| p.exists && p.state.as_deref() == Some("enabled"));
    match action {
        PauseAction::Pause if control.paused => blockers.push(Blocker::AlreadyPaused),
        PauseAction::Resume if !control.paused => blockers.push(Blocker::NotPaused),
        PauseAction::Resume if !persona_available => blockers.push(Blocker::PersonaUnavailable),
        _ => {}
    }
    if counts.total > TRANSITION_LIMIT {
        blockers.push(Blocker::BacklogOverLimit {
            total: counts.total,
            limit: TRANSITION_LIMIT,
        });
    }
    // A pause takes one revision and the resume after it another: a pause is refused unless
    // both fit, so no workflow is ever left paused with no revision to resume at.
    let needed = match action {
        PauseAction::Pause => 2,
        PauseAction::Resume => 1,
    };
    if control.revision.checked_add(needed).is_none() {
        blockers.push(Blocker::RevisionExhausted);
    }

    let mut warnings = Vec::new();
    if counts.started > 0 {
        warnings.push(Warning::StartedMayContinue {
            runs: counts.started,
        });
    }
    if counts.legacy_held > 0 {
        warnings.push(Warning::LegacyHeldNotDelivered {
            runs: counts.legacy_held,
        });
    }
    if counts.queued > 0 {
        warnings.push(Warning::QueuedRuns {
            runs: counts.queued,
        });
    }
    if counts.cancel_requested > 0 {
        warnings.push(Warning::CancelRequested {
            runs: counts.cancel_requested,
        });
    }
    let bound_generation = binding.as_ref().map(|(_, generation)| *generation);
    if webhook {
        match &source {
            Some(s) if s.target_matches && Some(s.generation) == bound_generation => {
                if s.state == SourceState::Stopped {
                    warnings.push(Warning::SourceStopped);
                }
            }
            _ => warnings.push(Warning::SourceNotBound),
        }
    }
    if action == PauseAction::Pause && !persona_available {
        warnings.push(Warning::PersonaUnavailable);
    }
    warnings.push(Warning::RuntimeChecksApply);

    let mut sentences = Vec::new();
    if action == PauseAction::Pause {
        for subscription in &subscriptions {
            if let Some(sentence) = pause_sentence(tx, workflow_id, subscription)? {
                sentences.push(sentence);
            }
        }
    }
    let (clock_once, cron_occurrences, cron_skipped) = if action == PauseAction::Resume {
        let cutoff = cutoff.ok_or(rusqlite::Error::InvalidQuery)?;
        let (cron_occurrences, cron_skipped) =
            due_cron_occurrences(tx, workflow_id, cutoff, cron_handled)?;
        if cron_skipped > 0 {
            sentences.push(format!(
                "{cron_skipped} échéance(s) ignorée(s) : plafond quotidien atteint"
            ));
        }
        (
            overdue_clock_once(tx, workflow_id, cutoff)?,
            cron_occurrences,
            cron_skipped,
        )
    } else {
        (None, Vec::new(), 0)
    };

    Ok(PauseSnapshot {
        action,
        workflow_id: workflow_id.to_owned(),
        workflow,
        subscriptions,
        binding,
        persona,
        source,
        control,
        counts,
        last_admission,
        runs,
        sentences,
        clock_once,
        cron_occurrences,
        cron_skipped,
        limit: TRANSITION_LIMIT,
        blockers,
        warnings,
    })
}

fn preview_of(snapshot: PauseSnapshot, key: &PauseKey) -> PausePreview {
    let token = snapshot.blockers.is_empty().then(|| key.sign(&snapshot));
    PausePreview { snapshot, token }
}

/// Writes the transition the snapshot allows, guarded by the control as the snapshot read it:
/// a row changed since is an error that rolls the transaction back.
fn apply(tx: &Transaction<'_>, s: &PauseSnapshot) -> rusqlite::Result<i64> {
    let revision = s.control.revision;
    let next = revision
        .checked_add(1)
        .ok_or(rusqlite::Error::IntegralValueOutOfRange(0, revision))?;
    let changed = match (s.action, s.control.present) {
        (PauseAction::Pause, false) => tx.execute(
            "INSERT INTO workflow_pause_control(workflow_id,paused,revision,admission_watermark)
             VALUES (?1,1,?2,0)",
            params![s.workflow_id, next],
        )?,
        (PauseAction::Pause, true) => tx.execute(
            "UPDATE workflow_pause_control SET paused=1, revision=?2
             WHERE workflow_id=?1 AND paused=0 AND revision=?3 AND admission_watermark=?4",
            params![s.workflow_id, next, revision, s.control.watermark],
        )?,
        (PauseAction::Resume, _) => tx.execute(
            "UPDATE workflow_pause_control SET paused=0, revision=?2
             WHERE workflow_id=?1 AND paused=1 AND revision=?3 AND admission_watermark=?4",
            params![s.workflow_id, next, revision, s.control.watermark],
        )?,
    };
    if changed != 1 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(next)
}

impl Store {
    /// The workflows whose daily cap stopped something, by workflow then day.
    pub(crate) fn cap_hits(&self) -> Result<Vec<CapHit>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT owner_id,key,CAST(value AS INTEGER) FROM kv_entry
                 WHERE owner_kind='cap.hit' ORDER BY owner_id,key",
            )?
            .query_map([], |r| {
                Ok(CapHit {
                    workflow_id: r.get(0)?,
                    day: r.get(1)?,
                    runs_per_day: r.get(2)?,
                })
            })?
            .collect()
        })
    }

    /// The facts a transition of `workflow` depends on, read in one snapshot, and the token that
    /// confirms them when nothing refuses it. A blocking read.
    pub(crate) fn workflow_pause_preview(
        &self,
        workflow: &str,
        action: PauseAction,
        key: &PauseKey,
        cutoff: Option<i64>,
        cron_handled: Arc<Mutex<HashMap<(String, i64), i64>>>,
    ) -> Result<PausePreview, StoreError> {
        self.read(|tx| {
            Ok(preview_of(
                snapshot(tx, workflow, action, cutoff, &cron_handled)?,
                key,
            ))
        })
    }

    /// Applies the transition when `tag` signs the facts the writer transaction reads now and
    /// nothing refuses it; otherwise writes nothing and returns the fresh preview.
    pub(crate) async fn confirm_workflow_pause(
        &self,
        workflow: String,
        action: PauseAction,
        tag: [u8; TOKEN_BYTES],
        key: std::sync::Arc<PauseKey>,
        cutoff: Option<i64>,
        cron_handled: Arc<Mutex<HashMap<(String, i64), i64>>>,
    ) -> Result<Confirmed, StoreError> {
        self.write(move |tx| {
            let snapshot = snapshot(tx, &workflow, action, cutoff, &cron_handled)?;
            // Blockers derive from signed facts, so a verified token has none; checking both
            // keeps a future fact outside the signature from ever applying a refused transition.
            if !key.verifies(&snapshot, &tag) || !snapshot.blockers.is_empty() {
                return Ok(Confirmed::Stale(Box::new(preview_of(snapshot, &key))));
            }
            Ok(Confirmed::Applied {
                revision: apply(tx, &snapshot)?,
            })
        })
        .await
    }
}
