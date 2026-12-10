//! Bodies of the owner's web API under `/api/v1/`: list pages, tasks, cards, the session and
//! RFC 9457 problem details. Times are RFC 3339 strings in UTC; ids are opaque strings.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default number of items in a list page.
pub const DEFAULT_LIMIT: u32 = 50;
/// Largest list page a client may ask for.
pub const MAX_LIMIT: u32 = 200;

/// One page of a list, newest first on an order fixed at creation.
///
/// `watermark` is the highest change-log sequence visible in the read that produced this page;
/// a client opens the change stream from the watermark of its first page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass as `?cursor=` to read the next, older page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub watermark: u64,
}

/// Who wrote a text, so a screen shows outside text as an observation, never as an instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Owner,
    Persona,
    Workflow,
    External,
}

/// A task's assignee or creator: `kind` with the persona or workflow id when there is one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Party {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// A task as every list and the change stream show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskItem {
    pub id: String,
    pub title: String,
    pub description: String,
    /// `task`, `suggestion` or `incident`.
    pub kind: String,
    pub category: String,
    /// `todo`, `running`, `waiting`, `blocked`, `done`, `failure` or `cancelled`.
    pub state: String,
    pub assignee: Party,
    pub creator: Party,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    /// Provenance of `title` and `description`.
    pub provenance: Provenance,
    /// Sent back as `If-Match` by an edit; also the task detail's `ETag`.
    pub revision: u64,
}

/// One task with the fields only its detail shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskDetail {
    #[serde(flatten)]
    pub item: TaskItem,
    pub required_rights: Vec<String>,
    pub evidence: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake_reason: Option<String>,
}

/// What a card asks about.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardSubject {
    /// A proposed structural change.
    Change { change_id: String },
    /// One iteration of a run's step.
    Step {
        run_id: String,
        node_id: String,
        iteration: u64,
    },
}

/// An authorization request as lists and the change stream show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardItem {
    pub id: String,
    /// `pending`, `approved`, `refused`, `expired` or `withdrawn`.
    pub state: String,
    pub subject: CardSubject,
    /// Exactly what the card shows and asks to approve.
    pub request: Value,
    pub options: Vec<String>,
    pub urgent: bool,
    /// The digest an answer must name, so an answer to another version is refused.
    pub binding: String,
    pub created_at: String,
    /// Past it, no answer counts as a refusal.
    pub expires_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// `telegram` or `web`, for an answered card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
}

/// `GET /api/v1/tasks` query. Filters are equality on fields of the list item.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskQuery {
    pub state: Option<String>,
    /// `owner`, `unassigned` or `persona:<id>`.
    pub assignee: Option<String>,
    pub category: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// `GET /api/v1/cards` query.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardQuery {
    pub state: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// How the caller of `GET /api/v1/session` is authenticated.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case")]
pub enum Session {
    /// A paired browser, until `expires_at`.
    Cookie { expires_at: String },
    /// The service's read-only bearer token.
    Bearer,
}

/// `POST /api/v1/pair/exchange` body.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairExchange {
    pub code: String,
}

/// One validation failure inside a `422 invalid` problem.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub message: String,
}

/// An RFC 9457 problem (`application/problem+json`) with a stable machine-readable `code`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub status: u16,
    pub title: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<Diagnostic>,
}

/// The media type of every error body.
pub const PROBLEM_CONTENT_TYPE: &str = "application/problem+json";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_detail_flattens_the_list_item_and_omits_absent_fields() {
        let detail = TaskDetail {
            item: TaskItem {
                id: "t".into(),
                title: "Pay EDF".into(),
                description: String::new(),
                kind: "task".into(),
                category: "bills".into(),
                state: "todo".into(),
                assignee: Party {
                    kind: "owner".into(),
                    id: None,
                },
                creator: Party {
                    kind: "persona".into(),
                    id: Some("budget".into()),
                },
                parent_id: None,
                due_at: Some("2026-12-08T07:00:00Z".into()),
                expires_at: None,
                source_label: None,
                provenance: Provenance::Persona,
                revision: 3,
            },
            required_rights: vec![],
            evidence: vec![],
            data: None,
            result: None,
            waiting_for: None,
            block_reason: None,
            wake_reason: None,
        };
        assert_eq!(
            serde_json::to_value(&detail).unwrap(),
            json!({
                "id": "t", "title": "Pay EDF", "description": "", "kind": "task",
                "category": "bills", "state": "todo", "assignee": {"kind": "owner"},
                "creator": {"kind": "persona", "id": "budget"},
                "due_at": "2026-12-08T07:00:00Z", "provenance": "persona", "revision": 3,
                "required_rights": [], "evidence": []
            })
        );
    }

    #[test]
    fn queries_refuse_unknown_fields_and_sessions_name_their_credential() {
        assert!(serde_json::from_value::<TaskQuery>(json!({"colour": "red"})).is_err());
        assert!(serde_json::from_value::<PairExchange>(json!({"code": "c", "x": 1})).is_err());
        assert_eq!(
            serde_json::to_value(Session::Bearer).unwrap(),
            json!({"via": "bearer"})
        );
        assert_eq!(
            serde_json::to_value(CardSubject::Change {
                change_id: "c".into()
            })
            .unwrap(),
            json!({"kind": "change", "change_id": "c"})
        );
    }
}
