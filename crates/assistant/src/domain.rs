//! Durable assistant domain state. Times are UTC Unix milliseconds; IDs are opaque strings.
//! Domain events are committed with their changes and can be resumed by sequence number.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

pub type Result<T> = std::result::Result<T, Error>;

/// Entity kind marking a decision as owned by a workflow runtime (`crate::workflow`).
pub(crate) const WORKFLOW_OWNED_DECISION: &str = "workflow_pending_decision";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("invalid stored JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{kind} not found: {id}")]
    NotFound { kind: String, id: String },
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("stale state: {0}")]
    Stale(String),
    #[error("undo expired")]
    UndoExpired,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Persona {
    pub id: String,
    pub name: String,
    pub role: String,
    pub topic: String,
    pub may: Vec<String>,
    pub asks_first: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkItem {
    pub id: String,
    pub title: String,
    /// Domain kind such as `bill`, `watch`, or `incident`; absent in older records.
    #[serde(default)]
    pub kind: Option<String>,
    /// Open statuses are domain-defined (e.g. `watching`); `done` and `paid` are closed.
    pub status: String,
    pub persona_id: String,
    pub next_actor: String,
    pub waiting_for: String,
    pub why: String,
    pub due_at: Option<i64>,
    pub facts: Value,
    pub workflow_id: Option<String>,
    pub created_at: i64,
}

impl WorkItem {
    pub fn is_closed(&self) -> bool {
        matches!(self.status.as_str(), "done" | "paid")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub id: String,
    pub item_id: String,
    pub kind: String,
    pub label: String,
    pub reference: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Handoff {
    pub id: String,
    pub item_id: String,
    pub actor: String,
    pub description: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Decision {
    pub id: String,
    pub item_id: String,
    pub persona_id: String,
    pub kind: String,
    pub title: String,
    pub context: String,
    /// IDs of evidence attached to this decision's item.
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub options: Vec<String>,
    pub status: DecisionStatus,
    pub answer: Option<String>,
    pub answered_via: Option<String>,
    pub answered_at: Option<i64>,
    pub withdrawn_reason: Option<String>,
    /// When the decision was withdrawn; absent in records written before it was stored, where
    /// reads take it from the durable `decision.withdrawn` event.
    #[serde(default)]
    pub withdrawn_at: Option<i64>,
    /// When the decision stopped being pending: `answered_at` or `withdrawn_at`.
    #[serde(default)]
    pub closed_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    Pending,
    Answered,
    Withdrawn,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    pub id: String,
    pub item_id: String,
    pub title: String,
    pub context: String,
    pub expires_at: i64,
    pub status: SuggestionStatus,
    /// When the suggestion left Today: `expires_at` once expired, the hide time once hidden.
    #[serde(default)]
    pub closed_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionStatus {
    Active,
    Hidden,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub id: String,
    /// A linked item event when present; `routine` independently marks routine activity.
    pub item_id: Option<String>,
    pub persona_id: Option<String>,
    pub description: String,
    pub routine: bool,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub persona_id: String,
    pub status: String,
    pub current_version: Option<i64>,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowVersion {
    pub id: String,
    pub workflow_id: String,
    pub version: i64,
    pub definition: Value,
    /// Original workflow definition, preserved for inspection and diffs.
    #[serde(default)]
    pub definition_text: Option<String>,
    pub diff: String,
    pub test_cases: Value,
    pub permission_delta: Vec<String>,
    /// Full permission set; `None` denotes a legacy version whose set is unknown.
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    pub granted: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowRun {
    pub id: String,
    pub workflow_id: String,
    pub version: i64,
    pub status: String,
    pub path: Value,
    pub item_id: Option<String>,
    #[serde(default)]
    pub created_item_id: Option<String>,
    #[serde(default)]
    pub changed_item_id: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Reminder {
    pub id: String,
    pub item_id: String,
    pub due_at: i64,
    pub status: ReminderStatus,
    pub message: String,
    pub fired_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReminderStatus {
    Pending,
    Fired,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub seq: i64,
    pub kind: String,
    pub entity_id: String,
    pub at: i64,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceHealth {
    pub source: String,
    pub status: String,
    pub checked_at: String,
    pub last_ok_at: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UndoToken {
    pub id: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkCounts {
    pub open: usize,
    pub done: usize,
    pub all: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ItemDetail {
    pub item: WorkItem,
    pub evidence: Vec<Evidence>,
    pub handoffs: Vec<Handoff>,
    pub decisions: Vec<Decision>,
    pub suggestions: Vec<Suggestion>,
    pub reminders: Vec<Reminder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Today {
    pub needs_you: Vec<WorkItem>,
    pub decisions: Vec<Decision>,
    pub team: Vec<WorkItem>,
    pub suggestions: Vec<Suggestion>,
    pub activities: Vec<Activity>,
    pub done_recently: Vec<WorkItem>,
    pub health: Vec<SourceHealth>,
}

/// Independent connection to the existing `work.db`; migrations never change its legacy tables.
pub struct DomainStore {
    conn: Connection,
}

impl DomainStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::initialize(Connection::open(path)?)
    }

    pub(crate) fn in_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS assistant_domain_migrations (version INTEGER PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS source_health (source TEXT PRIMARY KEY, status TEXT NOT NULL CHECK (status IN ('ok','unchecked')), checked_at TEXT NOT NULL, last_ok_at TEXT, error TEXT);")?;
        let version: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM assistant_domain_migrations",
            [],
            |r| r.get(0),
        )?;
        if version > 1 {
            return Err(Error::Invalid(format!(
                "unsupported domain schema version {version}"
            )));
        }
        if version == 0 {
            tx.execute_batch("CREATE TABLE assistant_domain_entities (kind TEXT NOT NULL, id TEXT NOT NULL, parent_id TEXT, body TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1, PRIMARY KEY(kind,id));
                CREATE INDEX assistant_domain_parent ON assistant_domain_entities(kind,parent_id);
                CREATE TABLE assistant_domain_events (seq INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, entity_id TEXT NOT NULL, at INTEGER NOT NULL, data TEXT NOT NULL);
                CREATE TABLE assistant_domain_undo (id TEXT PRIMARY KEY, kind TEXT NOT NULL, entity_id TEXT NOT NULL, revision INTEGER NOT NULL, before_body TEXT NOT NULL, expires_at INTEGER NOT NULL, used INTEGER NOT NULL DEFAULT 0);
                INSERT INTO assistant_domain_migrations(version) VALUES (1);")?;
        }
        tx.commit()?;
        Ok(Self { conn })
    }

    fn write(&mut self, f: impl FnOnce(&Transaction<'_>) -> Result<()>) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        f(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Runs `f` in one immediate transaction, so another module of this crate can compose the
    /// `*_in` operations below: every entity change and its domain event commit together.
    pub(crate) fn transact<T, E: From<rusqlite::Error>>(
        &mut self,
        f: impl FnOnce(&Transaction<'_>) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn insert_persona(&mut self, value: &Persona, now: i64) -> Result<()> {
        nonempty(&value.name, "name")?;
        self.write(|tx| insert(tx, "persona", &value.id, None, value, now))
    }
    pub fn insert_item(&mut self, value: &WorkItem, now: i64) -> Result<()> {
        self.write(|tx| insert_item_in(tx, value, now))
    }
    /// Compare-and-swap an open item's fields. Closing uses `complete_item` instead.
    pub fn update_item(&mut self, expected: &WorkItem, value: &WorkItem, now: i64) -> Result<()> {
        if expected.id != value.id || value.is_closed() || value.status.trim().is_empty() {
            return Err(Error::Invalid("item identity or status is invalid".into()));
        }
        nonempty(&value.title, "title")?;
        self.write(|tx| {
            let (current, rev): (WorkItem, _) = get_required(tx, "item", &value.id)?;
            if current != *expected || current.is_closed() {
                return Err(Error::Stale("item changed or is closed".into()));
            }
            require(tx, "persona", &value.persona_id)?;
            if let Some(id) = &value.workflow_id {
                require(tx, "workflow", id)?;
            }
            update(tx, "item", &value.id, rev, value, "item.updated", now)
        })
    }
    pub fn add_evidence(&mut self, value: &Evidence, now: i64) -> Result<()> {
        self.write(|tx| add_evidence_in(tx, value, now))
    }
    pub fn add_handoff(&mut self, value: &Handoff, now: i64) -> Result<()> {
        self.write(|tx| {
            require(tx, "item", &value.item_id)?;
            insert(tx, "handoff", &value.id, Some(&value.item_id), value, now)
        })
    }
    pub fn insert_decision(&mut self, value: &Decision, now: i64) -> Result<()> {
        self.write(|tx| insert_decision_in(tx, value, now))
    }
    pub fn answer_decision(
        &mut self,
        id: &str,
        answer: &str,
        via: &str,
        now: i64,
    ) -> Result<Decision> {
        self.transact(|tx| {
            // A workflow-owned decision's answer has effects only the workflow runtime may apply,
            // after authenticating the owner, in the same transaction as the answer. Answering it
            // here would consume the decision with no proof of who answered.
            if get::<Value>(tx, WORKFLOW_OWNED_DECISION, id)?.is_some() {
                return Err(Error::Invalid(
                    "decision belongs to a workflow; answer it through the workflow runtime".into(),
                ));
            }
            answer_decision_in(tx, id, answer, via, now)
        })
    }
    pub fn withdraw_decision(&mut self, id: &str, reason: &str, now: i64) -> Result<Decision> {
        self.transact(|tx| withdraw_decision_in(tx, id, reason, now))
    }
    pub fn insert_suggestion(&mut self, value: &Suggestion, now: i64) -> Result<()> {
        if value.status != SuggestionStatus::Active
            || value.closed_at.is_some()
            || value.expires_at <= now
        {
            return Err(Error::Invalid(
                "suggestion must be active and unexpired".into(),
            ));
        }
        self.write(|tx| {
            let (item, _): (WorkItem, _) = get_required(tx, "item", &value.item_id)?;
            if item.is_closed() {
                return Err(Error::Stale("item is closed".into()));
            }
            insert(
                tx,
                "suggestion",
                &value.id,
                Some(&value.item_id),
                value,
                now,
            )
        })
    }
    pub fn add_activity(&mut self, value: &Activity, now: i64) -> Result<()> {
        self.write(|tx| {
            if let Some(id) = &value.item_id {
                require(tx, "item", id)?;
            }
            if let Some(id) = &value.persona_id {
                require(tx, "persona", id)?;
            }
            insert(
                tx,
                "activity",
                &value.id,
                value.item_id.as_deref(),
                value,
                now,
            )
        })
    }
    pub fn insert_workflow(&mut self, value: &Workflow, now: i64) -> Result<()> {
        if value.current_version.is_some() {
            return Err(Error::Invalid("new workflow has no active version".into()));
        }
        self.write(|tx| {
            require(tx, "persona", &value.persona_id)?;
            insert(tx, "workflow", &value.id, None, value, now)
        })
    }
    /// Update workflow metadata without bypassing version activation.
    pub fn update_workflow(
        &mut self,
        expected: &Workflow,
        value: &Workflow,
        now: i64,
    ) -> Result<()> {
        if expected.id != value.id || expected.current_version != value.current_version {
            return Err(Error::Invalid(
                "workflow identity or active version changed".into(),
            ));
        }
        self.write(|tx| {
            let (current, rev): (Workflow, _) = get_required(tx, "workflow", &value.id)?;
            if current != *expected {
                return Err(Error::Stale("workflow changed".into()));
            }
            require(tx, "persona", &value.persona_id)?;
            update(
                tx,
                "workflow",
                &value.id,
                rev,
                value,
                "workflow.updated",
                now,
            )
        })
    }
    /// Adds and activates an immutable version; a permission delta needs an explicit grant.
    pub fn activate_workflow_version(&mut self, value: &WorkflowVersion, now: i64) -> Result<()> {
        if value
            .definition_text
            .as_deref()
            .is_none_or(|text| text.trim().is_empty())
        {
            return Err(Error::Invalid(
                "workflow definition text is required for new versions".into(),
            ));
        }
        if !value.permission_delta.is_empty() && !value.granted {
            return Err(Error::Invalid(
                "new permissions require an explicit grant".into(),
            ));
        }
        self.write(|tx| {
            let (mut w, rev): (Workflow, _) = get_required(tx, "workflow", &value.workflow_id)?;
            let versions: Vec<WorkflowVersion> =
                list_tx(tx, "workflow_version", Some(&value.workflow_id))?;
            if value.version <= 0
                || versions.iter().any(|v| v.version == value.version)
                || versions.iter().any(|v| v.version >= value.version)
            {
                return Err(Error::Stale("workflow version must increase".into()));
            }
            let permissions = value.permissions.as_ref().ok_or_else(|| {
                Error::Invalid("full permissions are required for new versions".into())
            })?;
            let proposed: std::collections::BTreeSet<_> = permissions.iter().collect();
            let delta: std::collections::BTreeSet<_> = value.permission_delta.iter().collect();
            if proposed.len() != permissions.len()
                || delta.len() != value.permission_delta.len()
                || permissions
                    .iter()
                    .chain(&value.permission_delta)
                    .any(|p| p.trim().is_empty())
            {
                return Err(Error::Invalid(
                    "permissions must be nonempty and unique".into(),
                ));
            }
            let previous = w
                .current_version
                .and_then(|v| versions.iter().find(|version| version.version == v))
                .and_then(|v| v.permissions.as_ref());
            let previous_set: std::collections::BTreeSet<_> =
                previous.into_iter().flatten().collect();
            let added: std::collections::BTreeSet<_> =
                proposed.difference(&previous_set).copied().collect();
            if added != delta {
                return Err(Error::Invalid(
                    "permission delta must equal newly granted permissions".into(),
                ));
            }
            insert(
                tx,
                "workflow_version",
                &value.id,
                Some(&value.workflow_id),
                value,
                now,
            )?;
            w.current_version = Some(value.version);
            update(tx, "workflow", &w.id, rev, &w, "workflow.activated", now)
        })
    }
    pub fn insert_run(&mut self, value: &WorkflowRun, now: i64) -> Result<()> {
        self.write(|tx| insert_run_in(tx, value, now))
    }
    pub fn update_run(&mut self, value: &WorkflowRun, now: i64) -> Result<()> {
        self.write(|tx| update_run_in(tx, value, now))
    }
    pub fn insert_reminder(&mut self, value: &Reminder, now: i64) -> Result<()> {
        self.write(|tx| insert_reminder_in(tx, value, now))
    }

    /// Completes an item or hides a suggestion, returning a single-use ten-second undo token.
    pub fn complete_item(&mut self, id: &str, status: &str, now: i64) -> Result<UndoToken> {
        self.transact(|tx| complete_item_command_in(tx, id, status, now))
    }
    pub fn hide_suggestion(&mut self, id: &str, now: i64) -> Result<UndoToken> {
        let mut token = None;
        self.write(|tx| {
            let (mut s, rev): (Suggestion, _) = get_required(tx, "suggestion", id)?;
            if s.status != SuggestionStatus::Active || s.expires_at <= now {
                return Err(Error::Stale("suggestion is not active".into()));
            }
            let before = serde_json::to_string(&s)?;
            s.status = SuggestionStatus::Hidden;
            s.closed_at = Some(now);
            update(tx, "suggestion", id, rev, &s, "suggestion.hidden", now)?;
            timeline(
                tx,
                Some(&s.item_id),
                None,
                "Suggestion hidden; watch continues",
                true,
                now,
            )?;
            token = Some(make_undo(tx, "suggestion", id, rev + 1, &before, now)?);
            Ok(())
        })?;
        Ok(token.expect("transaction set undo"))
    }
    pub fn undo(&mut self, token: &str, now: i64) -> Result<()> {
        self.write(|tx| {
            let row: Option<(String, String, i64, String, i64, bool)> = tx.query_row("SELECT kind,entity_id,revision,before_body,expires_at,used FROM assistant_domain_undo WHERE id=?1", [token], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
            let (kind, id, rev, before, expires, used) = row.ok_or_else(|| Error::NotFound { kind: "undo".into(), id: token.into() })?;
            if used { return Err(Error::Stale("undo already used".into())); }
            if now >= expires { return Err(Error::UndoExpired); }
            let value: Value = serde_json::from_str(&before)?;
            let value = if kind == "item" {
                let created_seq: i64 = tx.query_row("SELECT seq FROM assistant_domain_events WHERE kind='undo.created' AND entity_id=?1", [token], |r| r.get(0))?;
                let intervening: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM assistant_domain_events WHERE seq>?1 AND (entity_id=?2 OR json_extract(data,'$.item_id')=?2))", params![created_seq,id], |r| r.get(0))?;
                if intervening { return Err(Error::Stale("item or related state changed".into())); }
                let reminders: Vec<(Reminder, i64)> = serde_json::from_value(value["reminders"].clone())?;
                for (reminder, reminder_rev) in reminders {
                    if reminder.due_at <= now { return Err(Error::Stale("a cancelled reminder is already due".into())); }
                    update(tx, "reminder", &reminder.id, reminder_rev, &reminder, "reminder.restored", now)?;
                }
                value["item"].clone()
            } else {
                let s: Suggestion = serde_json::from_value(value.clone())?;
                if s.expires_at <= now { return Err(Error::Stale("suggestion expired".into())); }
                let (item, _): (WorkItem, _) = get_required(tx, "item", &s.item_id)?;
                if item.is_closed() { return Err(Error::Stale("parent item is closed".into())); }
                value
            };
            update(tx, &kind, &id, rev, &value, &format!("{kind}.undone"), now)?;
            let item_id = if kind == "item" { Some(id.as_str()) } else { value.get("item_id").and_then(Value::as_str) };
            timeline(tx, item_id, None, "Change undone", kind == "suggestion", now)?;
            tx.execute("UPDATE assistant_domain_undo SET used=1 WHERE id=?1", [token])?; Ok(())
        })
    }

    /// Applies due suggestion expirations and reminder claims atomically. A fired reminder is
    /// a durable event, not proof that any external notification was delivered.
    pub fn fire_due(&mut self, now: i64) -> Result<Vec<Reminder>> {
        let mut fired = Vec::new();
        self.write(|tx| {
            let suggestions: Vec<Suggestion> = list_tx(tx, "suggestion", None)?;
            for mut s in suggestions {
                if s.status == SuggestionStatus::Active && s.expires_at <= now {
                    let (_, rev): (Suggestion, _) = get_required(tx, "suggestion", &s.id)?;
                    s.status = SuggestionStatus::Expired;
                    // It stopped being offered at its deadline, whenever this pass observed it.
                    s.closed_at = Some(s.expires_at);
                    update(tx, "suggestion", &s.id, rev, &s, "suggestion.expired", now)?;
                    timeline(
                        tx,
                        Some(&s.item_id),
                        None,
                        "Suggestion expired; watch continues",
                        true,
                        now,
                    )?;
                }
            }
            let reminders: Vec<Reminder> = list_tx(tx, "reminder", None)?;
            for mut r in reminders {
                if r.status == ReminderStatus::Pending && r.due_at <= now {
                    let (_, rev): (Reminder, _) = get_required(tx, "reminder", &r.id)?;
                    let (item, _): (WorkItem, _) = get_required(tx, "item", &r.item_id)?;
                    if item.is_closed() {
                        r.status = ReminderStatus::Cancelled;
                    } else {
                        r.status = ReminderStatus::Fired;
                        r.fired_at = Some(now);
                        fired.push(r.clone());
                    }
                    update(
                        tx,
                        "reminder",
                        &r.id,
                        rev,
                        &r,
                        if item.is_closed() {
                            "reminder.cancelled"
                        } else {
                            "reminder.fired"
                        },
                        now,
                    )?;
                }
            }
            Ok(())
        })?;
        Ok(fired)
    }

    pub fn personas(&self) -> Result<Vec<Persona>> {
        list(&self.conn, "persona", None)
    }
    pub fn items(&self) -> Result<Vec<WorkItem>> {
        list(&self.conn, "item", None)
    }
    pub fn decisions(&self) -> Result<Vec<Decision>> {
        closed_decisions(&self.conn, list(&self.conn, "decision", None)?)
    }
    pub fn suggestions(&self) -> Result<Vec<Suggestion>> {
        closed_suggestions(&self.conn, list(&self.conn, "suggestion", None)?)
    }
    /// Pending decisions and those closed within [`DECISION_HISTORY_MS`] of `now`.
    pub fn recent_decisions(&self, now: i64) -> Result<Vec<Decision>> {
        let cutoff = now.saturating_sub(DECISION_HISTORY_MS);
        Ok(self
            .decisions()?
            .into_iter()
            .filter(|d| {
                d.status == DecisionStatus::Pending || d.closed_at.is_some_and(|at| at >= cutoff)
            })
            .collect())
    }
    /// Offered suggestions and those that left Today within [`SUGGESTION_HISTORY_MS`] of `now`.
    /// An active suggestion past its deadline that no pass has expired yet counts as closed at
    /// its deadline.
    pub fn recent_suggestions(&self, now: i64) -> Result<Vec<Suggestion>> {
        let cutoff = now.saturating_sub(SUGGESTION_HISTORY_MS);
        Ok(self
            .suggestions()?
            .into_iter()
            .filter(|s| {
                let closed_at = match s.status {
                    SuggestionStatus::Active if s.expires_at > now => return true,
                    SuggestionStatus::Active => Some(s.expires_at),
                    _ => s.closed_at,
                };
                closed_at.is_some_and(|at| at >= cutoff)
            })
            .collect())
    }
    pub fn activities(&self) -> Result<Vec<Activity>> {
        list(&self.conn, "activity", None)
    }
    pub fn workflows(&self) -> Result<Vec<Workflow>> {
        list(&self.conn, "workflow", None)
    }
    pub fn workflow_versions(&self, id: &str) -> Result<Vec<WorkflowVersion>> {
        list(&self.conn, "workflow_version", Some(id))
    }
    pub fn runs(&self, id: &str) -> Result<Vec<WorkflowRun>> {
        list(&self.conn, "run", Some(id))
    }
    pub fn reminders(&self) -> Result<Vec<Reminder>> {
        list(&self.conn, "reminder", None)
    }
    pub fn item(&self, id: &str) -> Result<Option<WorkItem>> {
        Ok(get::<WorkItem>(&self.conn, "item", id)?.map(|(v, _)| v))
    }
    pub fn decision(&self, id: &str) -> Result<Option<Decision>> {
        get::<Decision>(&self.conn, "decision", id)?
            .map(|(v, _)| closed_decision(&self.conn, v))
            .transpose()
    }
    pub fn detail(&self, id: &str) -> Result<ItemDetail> {
        let (item, _): (WorkItem, _) = get_required(&self.conn, "item", id)?;
        Ok(ItemDetail {
            item,
            evidence: list(&self.conn, "evidence", Some(id))?,
            handoffs: list(&self.conn, "handoff", Some(id))?,
            decisions: closed_decisions(&self.conn, list(&self.conn, "decision", Some(id))?)?,
            suggestions: closed_suggestions(&self.conn, list(&self.conn, "suggestion", Some(id))?)?,
            reminders: list(&self.conn, "reminder", Some(id))?,
        })
    }
    pub fn counts(&self) -> Result<WorkCounts> {
        let items = self.items()?;
        let done = items.iter().filter(|i| i.is_closed()).count();
        Ok(WorkCounts {
            open: items.len() - done,
            done,
            all: items.len(),
        })
    }
    pub fn health(&self) -> Result<Vec<SourceHealth>> {
        let mut stmt = self.conn.prepare(
            "SELECT source,status,checked_at,last_ok_at,error FROM source_health ORDER BY source",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(SourceHealth {
                    source: r.get(0)?,
                    status: r.get(1)?,
                    checked_at: r.get(2)?,
                    last_ok_at: r.get(3)?,
                    error: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn today(&self, now: i64) -> Result<Today> {
        let items = self.items()?;
        let needs_you = items
            .iter()
            .filter(|i| !i.is_closed() && i.next_actor == "owner")
            .cloned()
            .collect();
        let team = items
            .iter()
            .filter(|i| !i.is_closed() && i.next_actor != "owner")
            .cloned()
            .collect();
        let mut done_recently: Vec<_> = items.into_iter().filter(WorkItem::is_closed).collect();
        let mut stmt = self.conn.prepare("SELECT entity_id, MAX(seq) FROM assistant_domain_events WHERE kind='item.completed' GROUP BY entity_id")?;
        let completions: std::collections::HashMap<String, i64> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        done_recently
            .sort_by_key(|i| std::cmp::Reverse(completions.get(&i.id).copied().unwrap_or(0)));
        done_recently.truncate(4);
        Ok(Today {
            needs_you,
            team,
            done_recently,
            decisions: self
                .decisions()?
                .into_iter()
                .filter(|d| d.status == DecisionStatus::Pending)
                .collect(),
            suggestions: self
                .suggestions()?
                .into_iter()
                .filter(|s| s.status == SuggestionStatus::Active && s.expires_at > now)
                .collect(),
            activities: self.activities()?,
            health: self.health()?,
        })
    }
    pub fn after(&self, seq: i64) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare("SELECT seq,kind,entity_id,at,data FROM assistant_domain_events WHERE seq>?1 ORDER BY seq LIMIT 256")?;
        let rows = stmt.query_map([seq], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut events = Vec::new();
        for row in rows {
            let (seq, kind, entity_id, at, data) = row?;
            events.push(Event {
                seq,
                kind,
                entity_id,
                at,
                data: serde_json::from_str(&data)?,
            });
        }
        Ok(events)
    }

    pub fn latest_sequence(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM assistant_domain_events",
            [],
            |r| r.get(0),
        )?)
    }
}

/// How long an answered or withdrawn decision stays in the recent window.
pub const DECISION_HISTORY_MS: i64 = 7 * 86_400_000;
/// How long a hidden or expired suggestion stays in the recent window.
pub const SUGGESTION_HISTORY_MS: i64 = 3 * 86_400_000;

/// Recorded time of the last transition of this kind, in durable event order.
fn last_event_at(conn: &Connection, kind: &str, id: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT at FROM assistant_domain_events WHERE kind=?1 AND entity_id=?2 ORDER BY seq DESC LIMIT 1",
            params![kind, id],
            |r| r.get(0),
        )
        .optional()?)
}

// Records written before closing times were stored carry none; their transition events, kept
// in the same transaction as the change, hold the true time. Reads fill it without rewriting
// the record, so older binaries still read the same bodies.
fn closed_decision(conn: &Connection, mut d: Decision) -> Result<Decision> {
    match d.status {
        DecisionStatus::Pending => {}
        DecisionStatus::Answered => {
            d.closed_at = d.closed_at.or(d.answered_at);
        }
        DecisionStatus::Withdrawn => {
            if d.withdrawn_at.is_none() {
                d.withdrawn_at = last_event_at(conn, "decision.withdrawn", &d.id)?;
            }
            d.closed_at = d.closed_at.or(d.withdrawn_at);
        }
    }
    Ok(d)
}
fn closed_decisions(conn: &Connection, values: Vec<Decision>) -> Result<Vec<Decision>> {
    values
        .into_iter()
        .map(|d| closed_decision(conn, d))
        .collect()
}
fn closed_suggestions(conn: &Connection, values: Vec<Suggestion>) -> Result<Vec<Suggestion>> {
    values
        .into_iter()
        .map(|mut s| {
            if s.closed_at.is_none() {
                s.closed_at = match s.status {
                    SuggestionStatus::Active => None,
                    SuggestionStatus::Expired => Some(s.expires_at),
                    SuggestionStatus::Hidden => last_event_at(conn, "suggestion.hidden", &s.id)?,
                };
            }
            Ok(s)
        })
        .collect()
}

fn nonempty(value: &str, name: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(Error::Invalid(format!("{name} cannot be empty")))
    } else {
        Ok(())
    }
}
fn validate_run_items(conn: &Connection, run: &WorkflowRun) -> Result<()> {
    for id in [&run.item_id, &run.created_item_id, &run.changed_item_id]
        .into_iter()
        .flatten()
    {
        require(conn, "item", id)?;
    }
    Ok(())
}
pub(crate) fn require(conn: &Connection, kind: &str, id: &str) -> Result<()> {
    let _: (Value, _) = get_required(conn, kind, id)?;
    Ok(())
}
pub(crate) fn get<T: DeserializeOwned>(
    conn: &Connection,
    kind: &str,
    id: &str,
) -> Result<Option<(T, i64)>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT body,revision FROM assistant_domain_entities WHERE kind=?1 AND id=?2",
            params![kind, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(body, rev)| Ok((serde_json::from_str(&body)?, rev)))
        .transpose()
}
pub(crate) fn get_required<T: DeserializeOwned>(
    conn: &Connection,
    kind: &str,
    id: &str,
) -> Result<(T, i64)> {
    get(conn, kind, id)?.ok_or_else(|| Error::NotFound {
        kind: kind.into(),
        id: id.into(),
    })
}
pub(crate) fn list<T: DeserializeOwned>(
    conn: &Connection,
    kind: &str,
    parent: Option<&str>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare("SELECT body FROM assistant_domain_entities WHERE kind=?1 AND (?2 IS NULL OR parent_id=?2) ORDER BY rowid")?;
    let rows = stmt.query_map(params![kind, parent], |r| r.get::<_, String>(0))?;
    let mut result = Vec::new();
    for row in rows {
        result.push(serde_json::from_str(&row?)?);
    }
    Ok(result)
}
fn list_tx<T: DeserializeOwned>(
    tx: &Transaction<'_>,
    kind: &str,
    parent: Option<&str>,
) -> Result<Vec<T>> {
    list(tx, kind, parent)
}
fn event(tx: &Transaction<'_>, kind: &str, id: &str, at: i64, body: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO assistant_domain_events(kind,entity_id,at,data) VALUES (?1,?2,?3,?4)",
        params![kind, id, at, body],
    )?;
    Ok(())
}

pub(crate) fn timeline(
    tx: &Transaction<'_>,
    item_id: Option<&str>,
    persona_id: Option<&str>,
    description: &str,
    routine: bool,
    at: i64,
) -> Result<()> {
    let activity = Activity {
        id: ulid::Ulid::generate().to_string(),
        item_id: item_id.map(str::to_owned),
        persona_id: persona_id.map(str::to_owned),
        description: description.to_owned(),
        routine,
        at,
    };
    insert(tx, "activity", &activity.id, item_id, &activity, at)
}
pub(crate) fn insert<T: Serialize>(
    tx: &Transaction<'_>,
    kind: &str,
    id: &str,
    parent: Option<&str>,
    value: &T,
    at: i64,
) -> Result<()> {
    nonempty(id, "id")?;
    let body = serde_json::to_string(value)?;
    tx.execute(
        "INSERT INTO assistant_domain_entities(kind,id,parent_id,body) VALUES (?1,?2,?3,?4)",
        params![kind, id, parent, body],
    )?;
    event(tx, &format!("{kind}.created"), id, at, &body)
}
pub(crate) fn update<T: Serialize>(
    tx: &Transaction<'_>,
    kind: &str,
    id: &str,
    revision: i64,
    value: &T,
    event_kind: &str,
    at: i64,
) -> Result<()> {
    let body = serde_json::to_string(value)?;
    if tx.execute("UPDATE assistant_domain_entities SET body=?1,revision=revision+1 WHERE kind=?2 AND id=?3 AND revision=?4", params![body,kind,id,revision])? != 1 { return Err(Error::Stale(format!("{kind} changed"))); }
    event(tx, event_kind, id, at, &body)
}
fn make_undo(
    tx: &Transaction<'_>,
    kind: &str,
    id: &str,
    revision: i64,
    before: &str,
    now: i64,
) -> Result<UndoToken> {
    let token = UndoToken {
        id: ulid::Ulid::generate().to_string(),
        expires_at: now
            .checked_add(10_000)
            .ok_or_else(|| Error::Invalid("time overflow".into()))?,
    };
    tx.execute("INSERT INTO assistant_domain_undo(id,kind,entity_id,revision,before_body,expires_at) VALUES (?1,?2,?3,?4,?5,?6)", params![token.id,kind,id,revision,before,token.expires_at])?;
    event(
        tx,
        "undo.created",
        &token.id,
        now,
        &json!({"kind":kind,"entity_id":id,"expires_at":token.expires_at}).to_string(),
    )?;
    Ok(token)
}

// Transaction-scoped operations: the single implementation of each `DomainStore` method of the
// same name, which runs it in its own transaction. The workflow runtime composes several in one
// transaction so a transition and its events commit together.

pub(crate) fn insert_item_in(tx: &Transaction<'_>, value: &WorkItem, now: i64) -> Result<()> {
    nonempty(&value.title, "title")?;
    if value.is_closed() {
        return Err(Error::Invalid("new item must be open".into()));
    }
    nonempty(&value.status, "status")?;
    require(tx, "persona", &value.persona_id)?;
    if let Some(id) = &value.workflow_id {
        require(tx, "workflow", id)?;
    }
    insert(tx, "item", &value.id, None, value, now)
}

pub(crate) fn add_evidence_in(tx: &Transaction<'_>, value: &Evidence, now: i64) -> Result<()> {
    require(tx, "item", &value.item_id)?;
    insert(tx, "evidence", &value.id, Some(&value.item_id), value, now)?;
    timeline(
        tx,
        Some(&value.item_id),
        None,
        "Evidence attached",
        false,
        now,
    )
}

pub(crate) fn insert_decision_in(tx: &Transaction<'_>, value: &Decision, now: i64) -> Result<()> {
    if value.status != DecisionStatus::Pending
        || value.answer.is_some()
        || value.answered_at.is_some()
        || value.answered_via.is_some()
        || value.withdrawn_reason.is_some()
        || value.withdrawn_at.is_some()
        || value.closed_at.is_some()
        || value.options.is_empty()
        || value.options.iter().any(|o| o.trim().is_empty())
    {
        return Err(Error::Invalid(
            "decision must be pending with nonempty options and no outcome".into(),
        ));
    }
    require(tx, "item", &value.item_id)?;
    require(tx, "persona", &value.persona_id)?;
    for id in &value.evidence_refs {
        let (evidence, _): (Evidence, _) = get_required(tx, "evidence", id)?;
        if evidence.item_id != value.item_id {
            return Err(Error::Invalid(
                "decision evidence belongs to another item".into(),
            ));
        }
    }
    insert(tx, "decision", &value.id, Some(&value.item_id), value, now)
}

pub(crate) fn answer_decision_in(
    tx: &Transaction<'_>,
    id: &str,
    answer: &str,
    via: &str,
    now: i64,
) -> Result<Decision> {
    nonempty(via, "via")?;
    let (mut d, rev): (Decision, i64) = get_required(tx, "decision", id)?;
    if d.status != DecisionStatus::Pending {
        return Err(Error::Stale(format!("decision is {:?}", d.status)));
    }
    if !d.options.iter().any(|o| o == answer) {
        return Err(Error::Invalid("answer is not an option".into()));
    }
    d.status = DecisionStatus::Answered;
    d.answer = Some(answer.into());
    d.answered_via = Some(via.into());
    d.answered_at = Some(now);
    d.closed_at = Some(now);
    update(tx, "decision", id, rev, &d, "decision.answered", now)?;
    timeline(
        tx,
        Some(&d.item_id),
        Some(&d.persona_id),
        "Decision answered",
        false,
        now,
    )?;
    Ok(d)
}

pub(crate) fn withdraw_decision_in(
    tx: &Transaction<'_>,
    id: &str,
    reason: &str,
    now: i64,
) -> Result<Decision> {
    nonempty(reason, "reason")?;
    let (mut d, rev): (Decision, i64) = get_required(tx, "decision", id)?;
    if d.status != DecisionStatus::Pending {
        return Err(Error::Stale(format!("decision is {:?}", d.status)));
    }
    d.status = DecisionStatus::Withdrawn;
    d.withdrawn_reason = Some(reason.into());
    d.withdrawn_at = Some(now);
    d.closed_at = Some(now);
    update(tx, "decision", id, rev, &d, "decision.withdrawn", now)?;
    timeline(
        tx,
        Some(&d.item_id),
        Some(&d.persona_id),
        "Decision withdrawn",
        false,
        now,
    )?;
    Ok(d)
}

pub(crate) fn insert_run_in(tx: &Transaction<'_>, value: &WorkflowRun, now: i64) -> Result<()> {
    require(tx, "workflow", &value.workflow_id)?;
    let versions: Vec<WorkflowVersion> = list_tx(tx, "workflow_version", Some(&value.workflow_id))?;
    if !versions.iter().any(|v| v.version == value.version) {
        return Err(Error::Invalid("unknown workflow version".into()));
    }
    validate_run_items(tx, value)?;
    insert(tx, "run", &value.id, Some(&value.workflow_id), value, now)
}

pub(crate) fn update_run_in(tx: &Transaction<'_>, value: &WorkflowRun, now: i64) -> Result<()> {
    let (old, rev): (WorkflowRun, _) = get_required(tx, "run", &value.id)?;
    if old.workflow_id != value.workflow_id
        || old.version != value.version
        || old.finished_at.is_some()
    {
        return Err(Error::Stale("run identity changed or run finished".into()));
    }
    if old.started_at != value.started_at
        || old
            .created_item_id
            .as_ref()
            .is_some_and(|id| value.created_item_id.as_ref() != Some(id))
    {
        return Err(Error::Stale("run start or created item changed".into()));
    }
    validate_run_items(tx, value)?;
    update(tx, "run", &value.id, rev, value, "run.updated", now)
}

pub(crate) fn insert_reminder_in(tx: &Transaction<'_>, value: &Reminder, now: i64) -> Result<()> {
    if value.status != ReminderStatus::Pending || value.fired_at.is_some() {
        return Err(Error::Invalid("new reminder must be pending".into()));
    }
    let (item, _): (WorkItem, _) = get_required(tx, "item", &value.item_id)?;
    if item.is_closed() {
        return Err(Error::Stale("item is closed".into()));
    }
    insert(tx, "reminder", &value.id, Some(&value.item_id), value, now)
}

/// Closes an open item and cancels its pending reminders. Returns the undo snapshot and the
/// item's new revision, for a caller that offers an undo.
pub(crate) fn complete_item_in(
    tx: &Transaction<'_>,
    id: &str,
    status: &str,
    now: i64,
) -> Result<(String, i64)> {
    if !matches!(status, "done" | "paid") {
        return Err(Error::Invalid("completion must be done or paid".into()));
    }
    let (mut item, rev): (WorkItem, _) = get_required(tx, "item", id)?;
    if item.is_closed() {
        return Err(Error::Stale("item is already closed".into()));
    }
    let mut cancelled = Vec::new();
    for mut reminder in list_tx::<Reminder>(tx, "reminder", Some(id))? {
        if reminder.status == ReminderStatus::Pending {
            let (_, reminder_rev): (Reminder, _) = get_required(tx, "reminder", &reminder.id)?;
            cancelled.push((reminder.clone(), reminder_rev + 1));
            reminder.status = ReminderStatus::Cancelled;
            update(
                tx,
                "reminder",
                &reminder.id,
                reminder_rev,
                &reminder,
                "reminder.cancelled",
                now,
            )?;
        }
    }
    let before = serde_json::to_string(&json!({"item":item,"reminders":cancelled}))?;
    item.status = status.into();
    update(tx, "item", id, rev, &item, "item.completed", now)?;
    timeline(
        tx,
        Some(id),
        Some(&item.persona_id),
        "Work item completed",
        false,
        now,
    )?;
    Ok((before, rev + 1))
}

pub(crate) fn complete_item_command_in(
    tx: &Transaction<'_>,
    id: &str,
    status: &str,
    now: i64,
) -> Result<UndoToken> {
    let (before, revision) = complete_item_in(tx, id, status, now)?;
    make_undo(tx, "item", id, revision, &before, now)
}
