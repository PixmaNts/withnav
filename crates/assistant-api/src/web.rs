//! Bodies of the owner's web API under `/api/v1/`: list pages, tasks, cards, workflows, runs,
//! the session and RFC 9457 problem details. Times are RFC 3339 strings in UTC; ids are opaque strings.

use crate::display::Display;
use crate::extension::SendAsk;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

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

/// One task `task_id` waits for: its id, title and current state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskDependencyItem {
    pub id: String,
    pub title: String,
    pub state: String,
}

/// The outside agent a task was entrusted to. `mode` and `version` are what the agent said of
/// itself: untrusted text, absent until the work ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskAgent {
    pub id: String,
    pub name: String,
    pub mode_wanted: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// What one part of a call shows: its name, and the call's own text with what reads as a
/// credential hidden and hidden characters written out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAskPart {
    pub label: String,
    pub text: String,
}

/// A permission question of an outside agent, waiting for the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAsk {
    pub id: String,
    pub task_id: String,
    pub task_title: String,
    pub agent: String,
    /// The whole call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<AgentAskPart>,
    /// Whether it may be allowed; `why_not` says why when it may not.
    pub can_allow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
    /// What the agent calls the option that allowing selects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_name: Option<String>,
    /// A secret is hidden in `parts`: what runs holds it.
    pub masked: bool,
    /// When it is refused for lack of an answer.
    pub expires_at: String,
}

/// The answer a running work was given to a question, which does not prove the agent received
/// it: by « vous », « ignorée », « délai », « retirée », « limite » (too many questions at once)
/// or « appel changé ».
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDecision {
    pub task_id: String,
    pub what: String,
    pub allowed: bool,
    pub by: String,
}

/// One thing that waits for the owner's answer, whichever work asks it. That work keeps it and
/// alone settles it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// `run:`, `app:`, `agent:` or `conversation:` then the work's own name of it.
    pub id: String,
    pub from: String,
    /// What is asked, in one line.
    pub text: String,
    /// The screen of the work that asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(flatten)]
    pub detail: QuestionDetail,
}

/// What each work shows before its answer. A conversation's is answered in the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "lowercase")]
pub enum QuestionDetail {
    Run(Box<CardItem>),
    App(Box<SendAsk>),
    Agent(Box<AgentAsk>),
    Conversation,
}

/// `GET /api/v1/questions`. With `?task=`, the agent's questions of that task and what it was
/// already answered.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Questions {
    pub items: Vec<Question>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decided: Vec<AgentDecision>,
}

/// `POST /api/v1/questions/{id}` body. Each kind of question takes some of these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "lowercase", deny_unknown_fields)]
pub enum Reply {
    /// A workflow's: one of its options.
    Option {
        option: String,
    },
    /// An app's or an outside agent's; `always` asks no more for that button of an app.
    Allow {
        #[serde(default)]
        always: bool,
    },
    Refuse,
    /// Not now: neither yes nor no.
    Ignore,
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
    /// Present only while the owner has manually put this task on hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_reason: Option<String>,
    /// Structured pairs a workflow-created task waits for, present only while an ordinary task
    /// is in state `waiting` and its stored wait is not the owner's manual marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_pairs: Option<BTreeMap<String, String>>,
    /// Provenance of `title` and `description`.
    pub provenance: Provenance,
    /// Who started the running turn, read from its live delegation lock: `board` for an
    /// automatic start, `owner` for the owner's manual start, `mission` for a mission firing
    /// and `coordinator` for a Coordinator delegation. Absent unless the task is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// The lock generation of the task's last attempt when the board started it (its evidence
    /// holds `start:board:<that generation>`); absent unless the board started that attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_start: Option<u64>,
    /// The task's workflow asked for an automatic start; absent unless set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_start: bool,
    /// The task's creation asked for its result to be sent to the owner on Telegram when it
    /// ends done; absent unless set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub result_request: bool,
    /// The tasks this task waits for: it starts only when each is `done`. At most eight, in id
    /// order; absent when it names no predecessor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskDependencyItem>,
    /// The outside agent this task was entrusted to; absent for every other task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<TaskAgent>,
    /// Sent back as `If-Match` by an edit; also the task detail's `ETag`.
    pub revision: u64,
}

/// `GET /api/v1/auto-tasks`: the configured automatic-start defaults, the live count running
/// across personas, and one entry per persona the host knows with its resolved limits.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AutoTasksStatus {
    pub per_persona: usize,
    pub total: usize,
    pub per_hour: usize,
    pub total_running: usize,
    pub personas: Vec<PersonaAutoTasksStatus>,
}

/// One persona's automatic-task state as `GET /api/v1/auto-tasks` reports it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PersonaAutoTasksStatus {
    pub persona: String,
    /// The host runs this persona's service now.
    pub served: bool,
    /// Its live definition switches automatic tasks on.
    pub on: bool,
    /// Its engine state is paused.
    pub paused: bool,
    /// Automatic tasks running for it now.
    pub running: usize,
    /// Automatic starts recorded for it in the current UTC hour.
    pub started_this_hour: usize,
    /// Concurrent automatic tasks resolved for this persona: its own override where set,
    /// otherwise the global `per_persona` default.
    pub concurrent: usize,
    /// Automatic starts per UTC hour resolved for this persona: its own override where set,
    /// otherwise the global `per_hour` default.
    pub per_hour: usize,
}

/// A passive reminder: it fires once or every `every_minutes`, and each firing leaves a
/// [`NoticeItem`]; nothing runs and no model is called.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerItem {
    pub id: String,
    pub label: String,
    /// `once` or `every`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u64>,
    /// When it fires next; absent once it is done or cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_due_at: Option<String>,
    /// `active`, `done` (a one-shot that fired) or `cancelled`.
    pub state: String,
    /// Who set it: `owner`, or `persona` with its id.
    pub created_by: Party,
    /// The conversation it was set from, when a persona set it in one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    pub created_at: String,
}

/// A mission the owner scheduled: at each deadline the host runs one turn of `persona` on
/// `goal`, unattended, tracked by a task of category `mission` (the owner's, assigned to the
/// persona). Unlike a timer, each firing spends a model turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionItem {
    pub id: String,
    pub persona: String,
    pub title: String,
    pub goal: String,
    /// `once` or `every`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u64>,
    /// When it fires next; absent once it is done or stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_due_at: Option<String>,
    /// `active`, `done` (a one-shot that fired) or `stopped`.
    pub state: String,
    pub created_at: String,
    /// When it last fired.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_fired_at: Option<String>,
    /// The task of its last firing; its outcome and evidence are the task's
    /// (`GET /api/v1/tasks/{id}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_task: Option<MissionTask>,
    /// The kept display this mission asks again; absent for a mission that runs a persona's turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_id: Option<String>,
}

/// A display the owner keeps (`GET /api/v1/displays`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KeptDisplay {
    pub id: String,
    /// The owner's name for it.
    pub name: String,
    /// `today` (on Aujourd'hui) or `page` (a page of its own).
    pub place: String,
    /// `as_is` (a dated copy), `recomputed` (its figures read again, no model) or `asked` (the
    /// question asked again).
    pub mode: String,
    pub answer: crate::display::Answer,
    /// Its stored answer cannot be read: it is named, shows nothing, and can be removed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreadable: bool,
    /// When its figures were read: the date of the answer, not of the day it was kept.
    pub read_at: String,
    /// When the owner kept it.
    pub created_at: String,
    /// The answer it was kept from.
    pub source: AnswerRef,
    /// What asks it again, when the owner chose a rhythm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mission: Option<MissionItem>,
    /// Why the last refresh gave nothing newer; absent once one succeeds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<RefreshFailure>,
    /// Whether it is being read again now.
    pub refreshing: bool,
}

/// One drawn answer of a conversation: the call that drew it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerRef {
    pub persona: String,
    pub conversation: String,
    pub call: String,
}

/// How an answer can be kept (`GET /api/v1/displays/offer`), told before the owner chooses.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KeepOffer {
    /// The name a copy would get: the answer's own title.
    pub name: String,
    /// What he had asked, which he may reword before it is asked again.
    pub question: String,
    /// The way that fits this answer: a [`KeptDisplay::mode`].
    pub best: String,
    pub recomputed: KeepWay,
    pub asked: KeepWay,
    /// The most calls to the model one new answer takes.
    pub model_calls: usize,
    /// What a recomputed display leaves out, in words.
    pub gone: Vec<String>,
    /// What a recomputed display would show, on the figures of the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<crate::display::Answer>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KeepWay {
    pub possible: bool,
    /// Why not, in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The name it would get, which judges no figure: what was read, or the owner's own question.
    pub name: String,
    /// What is read again each time, in order; empty when this way is closed.
    pub reads: Vec<OfferedRead>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OfferedRead {
    pub tool: String,
    pub arguments: String,
    /// Whether it names a date: the same one each time.
    pub dated: bool,
}

/// `POST /api/v1/displays`: the owner keeps an answer.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepRequest {
    pub source: AnswerRef,
    pub name: String,
    pub place: String,
    pub mode: String,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub rhythm: Option<RhythmRequest>,
}

/// Every `hour`, every `day` at `HH:MM`, or every `week` on `day` at `HH:MM`, on his clock.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RhythmRequest {
    pub every: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// `monday` to `sunday`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
}

/// `PATCH /api/v1/displays/{id}`: a new name, a new place, or both.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptChange {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RefreshFailure {
    pub at: String,
    pub reason: String,
}

/// The task of a mission's last firing, as the mission list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionTask {
    pub id: String,
    /// The task's state: `running`, `done`, `blocked`, `failure` or `cancelled`.
    pub state: String,
}

/// A timer's firing the owner reads in Aujourd'hui or in the conversation it came from. A
/// further firing of the same timer while this one is unread is counted here (`occurrences`)
/// instead of a second notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeItem {
    pub id: String,
    pub timer_id: String,
    pub label: String,
    /// The latest occurrence this notice stands for.
    pub due_at: String,
    pub fired_at: String,
    /// How many occurrences it stands for: more than one after missed intervals.
    pub occurrences: u64,
    pub created_by: Party,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acknowledged_at: Option<String>,
    /// Set on a message of an extension, which has no timer (`timer_id` is empty): its title is
    /// `label`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<NoticeExtension>,
    /// The text of that message: the extension's own words, never Bosco's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The extension a message comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeExtension {
    pub id: String,
    pub title: String,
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
    /// How the task's latest persona attempt was interrupted; absent when it never was, or is
    /// running again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interruption: Option<TaskInterruption>,
}

/// The latest attempt of a persona task when it ended before its turn did, as the task card tells
/// the owner whether anything may have happened outside.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInterruption {
    /// The attempt's lock generation.
    pub attempt: u64,
    /// `stopped` (every outside call settled or only read) or `outcome_unknown` (a call that can
    /// act outside never settled).
    pub outcome: String,
    /// For `outcome_unknown`, the calls whose effect is in doubt, in the order they started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain_calls: Vec<UncertainCall>,
    /// The Coordinator's incident task for an `outcome_unknown` attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident_id: Option<String>,
}

/// One tool call an interrupted attempt started and never saw settle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UncertainCall {
    pub tool: String,
    pub call_id: String,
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
    /// For a withdrawn card, why: `replaced` (a newer proposal), `stale_base` (the workflow
    /// appeared since the proposal), `invalidated` (the stored version no longer validates or
    /// matches, or the model replacement that proposed it was undone) or `run_cancelled`; none for a card withdrawn before the engine recorded why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawal: Option<String>,
    /// For a change card, the change rendered from the stored version an approval activates;
    /// absent for a step card, and for a change whose stored bytes no longer match its digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<CardChange>,
    /// For a step card, its request's `context` laid out for reading: the context itself when it
    /// is a valid display, else its facts. Data of the run, never words of Bosco; the page and
    /// Telegram both draw this. `request` still holds the exact value the binding covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<Display>,
}

/// The structural change a card asks the owner to approve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardChange {
    /// `workflow` today.
    pub target_kind: String,
    pub target_id: String,
    /// The number of the proposed version.
    pub version: u64,
    /// The active version it replaces; absent for a new target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<u64>,
    /// SHA-256 of the proposed version's canonical JSON, 64 hex digits.
    pub proposed_hash: String,
    /// `{"added": [..], "removed": [..]}`: the rights an approval grants or takes away: declared
    /// inputs, `mcp:<server>/<tool>` for each MCP tool the version calls (a server id never holds
    /// `/`), `native:<tool>` for each native one, and `execute:<persona>` for each persona a callable contract allows to execute it.
    pub rights_delta: Value,
    /// For a pending workflow change, the rights it asks for that the owner had withdrawn, as
    /// they stand when the card is read: approving gives them back to this version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn_rights: Vec<WithdrawnRight>,
    /// The other workflows whose behaviour the change can alter, by id, as they stand when the
    /// card is read: those not retired whose active version calls the workflow, or starts on the
    /// source's event. Absent when they could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affected_readers: Option<Vec<String>>,
    /// The proposed definition in one sentence: `starts`, then `does`.
    pub sentence: String,
    /// What the proposed version does, in one sentence.
    pub does: String,
    /// When it starts, in one sentence.
    pub starts: String,
    /// The `sentence` of the active version a modification replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sentence: Option<String>,
    /// The workflow is retired: approving this version does not bring it back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retired: bool,
    /// For a source change, its schedule in one sentence (the cron sentence the server renders);
    /// absent for a workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// The whole proposed definition, as indented canonical JSON. For a new target every line
    /// is an addition.
    pub definition: String,
    /// For a modification, the active version's definition the change would replace, as indented
    /// JSON; absent for a new workflow. Lets the card show the difference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_definition: Option<String>,
    /// The last test-case report run on exactly this proposed version, while the host has kept
    /// it (memory only: a restart forgets it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_report: Option<TestCasesReport>,
    /// The MCP tools its agent steps list that are known to change nothing; the others may act
    /// outside.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reading_tools: Vec<String>,
}

/// `POST /api/v1/cards/{id}/answer` body: the option chosen (`approve`) or `refuse`, and the
/// binding the owner was shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardAnswer {
    pub option: String,
    pub binding: String,
    /// The card's `withdrawn_rights` as the owner was shown them: an approval whose list no
    /// longer matches is refused as `card_changed`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restores: Vec<WithdrawnRight>,
}

/// `POST /api/v1/cards/{id}/preview` body: the binding of the pending workflow modification card
/// to preview and how many of its most recent retained events to replay (default 10, 1 to 50).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardPreviewRequest {
    pub binding: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

/// What asking for an offline preview found: the bound candidate and, per replayed event, only
/// its outcome and bounded effects. Never an event payload, task title or data, or internal error
/// text; nothing is persisted and no live step runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardPreview {
    pub card_id: String,
    pub binding: String,
    pub workflow: String,
    pub base_version: i64,
    pub base_hash: String,
    pub proposed_version: i64,
    pub proposed_hash: String,
    /// When the current state was snapshotted, RFC 3339 UTC.
    pub snapshot_at: String,
    /// More matching retained events existed before the oldest included event.
    pub history_truncated: bool,
    /// At least one event stopped before the end of the proposed definition.
    pub partial: bool,
    /// At least one event's effect list or output value was cut by the bounds.
    pub truncated: bool,
    /// The replayed events in ascending admission order.
    pub events: Vec<CardPreviewEvent>,
}

/// One replayed event, in admission order, with only its outcome and bounded effects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardPreviewEvent {
    pub admission_sequence: i64,
    /// The event's own time, as admitted, RFC 3339: the clock of its replay.
    pub occurred: String,
    /// The event kind name, never its payload.
    pub kind: String,
    pub outcome: CardPreviewOutcome,
    pub outputs: Vec<CardPreviewOutput>,
    pub tasks: Vec<CardPreviewTaskEffect>,
    pub seen: Vec<CardPreviewSeenEffect>,
    /// This event's effect list or output value was cut by the bounds.
    pub truncated: bool,
}

/// How one replayed event ended on the proposed definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CardPreviewOutcome {
    /// The production driver finished the run on the proposed definition.
    Completed,
    /// A deterministic step failed; `code` is a closed stable code when one was recorded.
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// The run reached an `ask` step: it would ask the owner; no card was created.
    WouldAsk { step: String, options: Vec<String> },
    /// The run stopped before external or unsupported work; earlier effects were kept.
    Partial {
        step: String,
        reason: CardPreviewPartialReason,
    },
}

/// What a replayed event stopped before, when it did not reach the end of the definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardPreviewPartialReason {
    WouldWait,
    Tool,
    Model,
    Persona,
    Transform,
    Unsupported,
}

/// One declared output written by a replayed event; `value` is absent when its JSON exceeded the
/// bound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardPreviewOutput {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// What a task step did on the private copy: identity, action and state only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPreviewTaskEffect {
    pub id: String,
    pub action: CardPreviewTaskAction,
    pub state: String,
}

/// The task write a replayed step made on the private copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardPreviewTaskAction {
    Created,
    Updated,
}

/// One seen-key check or add on the private copy: set, mode and boolean result, never the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPreviewSeenEffect {
    pub set: String,
    pub mode: CardPreviewSeenMode,
    pub result: bool,
}

/// Whether the seen step checked the key or added it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardPreviewSeenMode {
    Check,
    Add,
}

/// The most test cases one request may carry.
pub const MAX_TEST_CASES: usize = 20;

/// The longest test-case name, in characters: a label is read in a card, not a document.
pub const MAX_TEST_CASE_NAME: usize = 120;

/// `POST /api/v1/cards/{id}/test-cases` body: bounded test cases for the workflow the pending
/// change card proposes, new or modified; or `rerun: true` alone to run again the cases last
/// run on this proposal (kept in memory, so a restart forgets them).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCasesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cases: Option<Vec<TestCase>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rerun: bool,
}

/// One test case: a synthetic event, canned results keyed by step id, and what the run must
/// come to. Nothing outside the private simulation is ever called.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCase {
    /// A label shown in the report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub event: TestEvent,
    /// Canned results by step id: a `decide` step's answer name (or `unsure`), an `agent`
    /// step's answer text (its declared `result` object when it declares one), a `tool` step's
    /// structured content, an `ask` step's chosen option (`null` for a refusal), a `call` step's
    /// outputs, a `transform` step's result.
    #[serde(default)]
    pub fixtures: BTreeMap<String, Value>,
    #[serde(default)]
    pub expect: TestExpectation,
}

/// The synthetic event a case runs on: the kind it names (omitted when the workflow subscribes
/// to one kind, or is call-only), its payload and the instant `now` reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestEvent {
    /// `kind@version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default)]
    pub payload: Value,
    /// RFC 3339; the host's current time when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred: Option<String>,
}

/// What a case expects. An absent `state` means `succeeded`; `outputs` names declared outputs
/// with their exact values; `tasks`, when present, lists exactly the tasks the run creates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestExpectation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Vec<ExpectedTask>>,
}

/// One task a case expects the run to create; the fields given must match exactly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedTask {
    pub title: String,
    /// `owner` or `persona:<id>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

/// How one case ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestVerdict {
    Pass,
    Fail,
    /// The run reached a step the simulation cannot run; nothing was checked past it.
    Partial,
}

/// One expectation a case missed, or a fixture it lacked. `code` is `state`, `output`, `task`
/// or `fixture_missing`; `expected` and `got` are bounded texts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestMismatch {
    pub code: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub got: Option<String>,
}

/// The step a partial case stopped before, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestPartial {
    pub step: String,
    pub reason: String,
}

/// One case's bounded report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestCaseReport {
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub verdict: TestVerdict,
    /// The private run's final state (`succeeded`, `failed`, `timed_out`, …); absent when the
    /// case stopped before the run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The step ids the run went through, in order (bounded).
    pub steps: Vec<String>,
    pub steps_truncated: bool,
    pub mismatches: Vec<TestMismatch>,
    /// Notes that do not fail the case, such as `unused_fixture`: a fixture keyed by a step id
    /// the workflow does not have (usually a typo).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<TestMismatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<TestPartial>,
}

/// The report of one test-case run, kept in memory for the card until the host restarts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestCasesReport {
    pub card_id: String,
    pub workflow: String,
    pub proposed_hash: String,
    /// When the cases ran, RFC 3339 UTC.
    pub ran_at: String,
    pub passed: u32,
    pub failed: u32,
    pub partial: u32,
    pub cases: Vec<TestCaseReport>,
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

/// An event kind and version a workflow subscribes to.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct KindRef {
    pub kind: String,
    pub version: u64,
}

/// When a workflow woken by the clock runs, as its approved version says, and where that stands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ClockWake {
    /// The instant as the approved version writes it: RFC 3339 with its own offset (or `Z`),
    /// to be shown as written.
    pub at: String,
    /// `scheduled`: the instant is still ahead. `due`: it has come and no run started yet: the
    /// host was off and catches up, or the workflow is not enabled or its persona is paused, in
    /// which case it starts once that changes. `started`: its one run exists (`run_id`,
    /// `run_state`).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The run's state, as in [`RunItem::state`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_state: Option<String>,
}

/// The home's webhook source, as `GET /api/v1/sources/webhook` shows it: never its token or
/// verifier.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebhookSource {
    /// Always `webhook`: one source per home.
    pub source: String,
    /// Always `webhook.wake@1`: a data-free wake.
    pub kind: String,
    /// The credential generation, from 1; a replacement bumps it, and an approval names one.
    pub generation: i64,
    /// The one new workflow the source was provisioned for.
    pub workflow: String,
    /// `active`, or `stopped` by the owner: a stop is never undone by a restart; only an
    /// offline replacement, at a new generation that needs a new approval, makes it admit again.
    pub state: String,
    /// The workflow's active version names this source at this generation as its only
    /// subscription. Until then, no event is admitted.
    pub approved: bool,
    /// Events admitted from the source, every generation included.
    pub events: i64,
}

/// One approved HTTP input source, as `GET /api/v1/sources` lists it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceItem {
    /// The source's id: `source.<definition id>`.
    pub id: String,
    /// The active definition version.
    pub active_version: u64,
    /// The approval generation; each approved version advances it.
    pub generation: i64,
    /// `active`, or `stopped` once the owner stops it.
    pub state: String,
    /// `unknown`, `checked` or `could_not_check`.
    pub health: String,
    /// When the last successful fetch was recorded, RFC 3339 in UTC; absent until one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success: Option<String>,
    /// The short fixed reason of the last failed fetch or run; absent after a success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// When the last failed check was recorded, RFC 3339 UTC; absent after a success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_at: Option<String>,
}

/// `GET /api/v1/sources`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Sources {
    pub sources: Vec<SourceItem>,
}

/// `GET /api/v1/outages`: what does not work now.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Outages {
    pub workflows: Vec<WorkflowOutage>,
    pub sources: Vec<SourceOutage>,
    /// The enabled workflows that reached their runs of the day.
    pub capped: Vec<CappedWorkflow>,
    /// The last nightly backup, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupOutage>,
}

/// A workflow whose starts are skipped until midnight.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CappedWorkflow {
    pub workflow_id: String,
    pub runs_per_day: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BackupOutage {
    /// When it failed, RFC 3339 in UTC.
    pub at: String,
    /// A short fixed reason, without any path.
    pub reason: String,
}

/// An enabled workflow whose last finished run ended because an outside service did not answer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowOutage {
    pub workflow_id: String,
    /// The step that run stopped at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// When the first of the runs that ended so without another ending since did, RFC 3339 in UTC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

/// An active HTTP input source that failed its last three checks or more.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceOutage {
    pub source_id: String,
    /// The last failure's short fixed reason, as [`SourceItem::last_error`].
    pub reason: String,
    /// When the first of these checks failed, RFC 3339 in UTC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

/// `POST /api/v1/sources/webhook`: create the source for a new workflow, or, with `replace` and
/// the generation the owner saw, give it a new token for another new workflow.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookCreate {
    pub workflow: String,
    #[serde(default)]
    pub replace: bool,
    #[serde(default)]
    pub generation: Option<i64>,
}

/// The one answer that holds the source's token; it cannot be read again. No `Debug`, so it is
/// never written to a log by formatting it.
#[derive(Serialize)]
pub struct WebhookCreated {
    pub token: String,
    pub generation: i64,
    pub workflow: String,
    /// Where events are posted on this server.
    pub path: String,
}

/// `GET /api/v1/sources/webhook`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebhookStatus {
    /// Where the source stands, one of: `unprovisioned` (no source: `POST /api/v1/events`
    /// answers `404`); `stopped` (the owner stopped it: `401`, for good until an offline
    /// replacement); `awaiting_approval` (provisioned, its workflow not approved at this
    /// generation: `401`); `listener_ineligible` (approved, but this server listens beyond
    /// loopback or behind a public origin: `404`); `accepting`.
    pub status: String,
    /// A source is provisioned in this home.
    pub configured: bool,
    /// This server's listener admits source events: a loopback address and no public origin.
    /// Otherwise `POST /api/v1/events` answers `404` whatever is provisioned.
    pub listener_eligible: bool,
    /// `POST /api/v1/events` admits events now: eligible listener, source active, workflow
    /// approved at its generation.
    pub accepting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<WebhookSource>,
}

/// `POST /api/v1/events`'s `202`: the admission id of the event, new or already admitted. It
/// says the event is stored with its run, never that the run has finished.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventAccepted {
    pub admission_id: i64,
    /// The same event (same id, same fields) was admitted before; nothing new was created.
    pub duplicate: bool,
}

/// The acknowledgement a pause confirmation must carry: what has started is not stopped.
pub const PAUSE_ACKNOWLEDGEMENT: &str = "pause_does_not_stop_started_runs";
/// The acknowledgement a resume confirmation must carry: queued runs may call tools and cost.
pub const RESUME_ACKNOWLEDGEMENT: &str = "resume_may_start_calls_and_costs";

/// `GET /api/v1/workflows/{id}/pause?action=pause|resume`: what the transition would do now, read
/// in one snapshot, and the token that confirms exactly it. Every counter that can exceed a
/// JavaScript number's safe range is a decimal string. Never a payload, a sender's event id, the
/// source's token or verifier.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowPausePreview {
    /// `pause` or `resume`.
    pub action: String,
    pub workflow: PauseWorkflow,
    /// The persona the workflow names; `null` when it names none.
    pub persona: Option<PausePersona>,
    /// The home's webhook source; `null` when none is provisioned.
    pub source: Option<PauseSource>,
    pub control: PauseControl,
    /// Exact counts of the runs not finished, listed or not.
    pub counts: PauseCounts,
    /// The most runs not finished a transition accepts; above it, both are refused.
    pub limit: i64,
    /// `runs` lists every run not finished. `false` above `limit`: `runs` is empty, the counts
    /// stay exact, and a blocker refuses the transition.
    pub complete: bool,
    /// By admission order.
    pub runs: Vec<PauseRun>,
    /// One French sentence per trigger of this workflow, saying what pausing it does; on a
    /// resume preview, the sentence saying how many cron occurrences the daily cap skips when
    /// it cuts, if any.
    pub sentences: Vec<String>,
    /// Resume only: the overdue one-shot clock instant that will run once, as the approved
    /// version wrote it; `null` when none is waiting.
    pub clock_once: Option<String>,
    /// Resume only: the cron occurrence instants the next scan would admit, oldest first, in
    /// UTC RFC 3339, limited to what the daily cap leaves room for; empty when the next scan
    /// would admit none.
    pub cron_occurrences: Vec<String>,
    /// Resume only: how many of the cron occurrences the next scan computes the daily cap will
    /// skip; 0 when none.
    pub cron_skipped: i64,
    /// Why the transition is refused now; empty when `preview_token` is set.
    pub blockers: Vec<PauseNotice>,
    /// What the owner is told, transition allowed or not.
    pub warnings: Vec<PauseNotice>,
    /// The `acknowledge` value the confirmation must carry.
    pub acknowledge: String,
    /// Confirms exactly this preview, for this workflow and action, until a fact it shows
    /// changes or the server restarts; `null` when a blocker refuses the transition.
    pub preview_token: Option<PreviewToken>,
}

/// 64 lowercase hex digits; masked from `Debug` output.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PreviewToken(pub String);

impl std::fmt::Debug for PreviewToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PreviewToken(<redacted>)")
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PauseWorkflow {
    pub id: String,
    /// `enabled`, `disabled` or `invalid`.
    pub state: String,
    pub mode: String,
    pub active_version: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PausePersona {
    pub id: String,
    pub exists: bool,
    /// `enabled` or `paused`; `null` when the persona does not exist.
    pub state: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PauseSource {
    /// `active` or `stopped`; neither transition changes it.
    pub state: String,
    pub generation: String,
    /// The source was provisioned for this workflow.
    pub target_matches: bool,
    /// This workflow's active version names the source at its current generation.
    pub approved: bool,
}

/// The workflow's pause control: revision `0`, not paused, before any transition.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PauseControl {
    pub paused: bool,
    pub revision: String,
    /// Events admitted while paused, ever.
    pub watermark: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PauseCounts {
    pub total: i64,
    /// Held without a version before any pause: neither transition delivers them.
    pub legacy_held: i64,
    /// Waiting to start, each on its pinned version.
    pub queued: i64,
    /// Running or waiting: neither transition stops them.
    pub started: i64,
    pub cancel_requested: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PauseRun {
    /// `event:{admission}:{workflow}` for an event's run: the engine's admission number, never
    /// the sender's event id.
    pub id: String,
    pub sequence: String,
    /// The pinned version; `null` for a legacy held run.
    pub version: Option<String>,
    /// `legacy_held`, `queued` or `started`.
    pub class: String,
    pub cancel_requested: bool,
    pub claim_generation: String,
}

/// One blocker or warning: a stable `code`, and the runs it concerns when it counts some.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PauseNotice {
    pub code: String,
    pub runs: Option<i64>,
}

/// `POST /api/v1/workflows/{id}/pause` and `/resume` body; any other field is malformed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowPauseRequest {
    pub preview_token: PreviewToken,
    /// [`PAUSE_ACKNOWLEDGEMENT`] or [`RESUME_ACKNOWLEDGEMENT`], as the endpoint asks.
    pub acknowledge: String,
}

/// A committed transition: the control's new revision and whether the workflow is paused now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowPauseApplied {
    pub revision: String,
    pub paused: bool,
}

/// What retiring a workflow, or bringing it back, would act on now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowRetirement {
    /// `enabled`, `disabled` (retired) or `invalid`.
    pub state: String,
    /// The version that runs once the workflow is in service; `null` while none is active.
    pub active_version: Option<u64>,
    /// One French sentence per consequence of the action this state offers.
    pub sentences: Vec<String>,
    /// Why that action would be refused now, as the confirmation's `409` code; `null` when it
    /// would be accepted.
    pub refusal: Option<String>,
    /// The refusal in one French sentence naming what is missing, when the code alone cannot.
    pub reason: Option<String>,
}

/// The confirmation of a retirement or of a return to service: the state and version the owner
/// read. A workflow that no longer matches them is left as it is.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRetirementRequest {
    pub state: String,
    pub active_version: Option<u64>,
}

/// A committed retirement or return: the workflow's state now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowRetirementApplied {
    pub state: String,
}

/// The recurring schedule that wakes a workflow, as its approved version names it, and where
/// it stands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CronWake {
    /// The five-field cron expression as written.
    pub expression: String,
    /// The IANA zone the expression is read in, or `UTC`.
    pub timezone: String,
    /// What happens to occurrences missed while the host was off: `once` (one run carrying the
    /// latest), `all` (one run each, at most 24; more runs once) or `skip`.
    pub catch_up: String,
    /// The schedule in plain French, such as "toutes les 5 minutes".
    pub schedule: String,
    /// The next occurrence after now, RFC 3339 in UTC to the second; absent when none comes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// `scheduled`: nothing is waiting to be admitted. `due`: occurrences have passed that no run
    /// has taken yet, because the workflow is disabled or its persona paused (the host admits
    /// them within a minute once that changes, by `catch_up`), or the host is not running.
    pub state: String,
    /// How many occurrences are waiting while `state` is `due`; at most 25, which means "more
    /// than 24" (a catch-up of that many runs once).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub waiting: u64,
    /// The last occurrence a run was started for, RFC 3339 in UTC to the second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// The run of that last occurrence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<String>,
    /// The state of that run, as in [`RunItem::state`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_state: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// The one task whose completion by the owner wakes a workflow, as its approved version names
/// it, and where that stands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerDoneWake {
    /// The task, by id.
    pub task_id: String,
    /// The revision the task has before the owner finishes it; only that transition, from to do
    /// to done, wakes the workflow, once.
    pub revision: u64,
    /// `pending`: the task is still an ordinary task to do at that revision; the owner's finish
    /// or move to done wakes the workflow if it is then enabled and its persona not paused
    /// (otherwise that completion wakes nothing and is not replayed). `stale`: the task changed
    /// (edited, reopened, finished while the workflow could not take it, by someone else, or
    /// removed) without waking it: it never will. `started`: its one run exists (`run_id`,
    /// `run_state`).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The run's state, as in [`RunItem::state`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_state: Option<String>,
}

/// A workflow as its list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowItem {
    pub id: String,
    /// `enabled`, `disabled` or `invalid`.
    pub state: String,
    /// `parallel` or `queued`.
    pub mode: String,
    /// The version new runs are pinned to; absent while none is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_version: Option<u64>,
    pub subscriptions: Vec<KindRef>,
    /// What the active version does, in one sentence the server computes from its definition.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    /// Consecutive failed or timed-out runs; the third invalidates the workflow.
    pub failure_streak: u64,
    /// The persona the workflow runs as; absent when the engine has none recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// Its one clock instant, for a workflow subscribed to `clock.once@1`; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockWake>,
    /// Its recurring schedule, for a workflow subscribed to `clock.cron@1`; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<CronWake>,
    /// Its one task, for a workflow subscribed to `kanban.owner_done@1`; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_done: Option<OwnerDoneWake>,
}

/// A workflow's active version as stored: the owner's read of its definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowDefinition {
    /// The stored canonical definition, a JSON object.
    pub definition: Value,
    pub persona: String,
    /// The active version, from 1.
    pub version: u64,
}

/// The callable contract of a workflow's active version, as declared and as it stands: who may
/// execute the workflow, which of them see it pinned (a context choice, never a right), and which
/// allowed personas still hold an unrevoked execute grant. `persona` is the linked persona the
/// workflow runs as, never an execute right by itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowCallable {
    pub description: String,
    /// The typed object input schema the active definition declares.
    pub input: Value,
    /// Personas the active definition allows to execute the workflow.
    pub allow: Vec<String>,
    /// Allowed personas the active definition pins into their context.
    pub pin: Vec<String>,
    /// Allowed personas that still hold an unrevoked, unexpired execute grant at the active
    /// version.
    pub effective: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
}

/// One callable workflow as an authorized persona reads it for discovery: its callable surface
/// and declared outputs, with whether the active version pins it for that persona. Pinning never
/// grants the execute right; an unauthorized persona never receives the item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallableWorkflowItem {
    pub id: String,
    /// The active version whose contract this is.
    pub version: u64,
    pub description: String,
    /// The typed object input schema the active definition declares.
    pub input: Value,
    pub outputs: Vec<OutputDeclaration>,
    /// Primary when pinned for this persona; secondary when only searchable.
    pub pinned: bool,
}

/// One stored version of a workflow, as its history shows it: metadata only, never the
/// definition itself.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowVersionItem {
    /// The version number, from 1; every proposal takes the next one, refused ones included.
    pub version: u64,
    /// SHA-256 of the version's canonical definition, 64 hex digits.
    pub hash: String,
    /// The active version this one was proposed on; absent for a first version and for a
    /// version the engine did not record a change for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<u64>,
    /// Whether this is the version new runs are pinned to now.
    pub active: bool,
    /// The version in one sentence; absent when its stored record does not read as a definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    /// The state of the change card that proposed it (`pending`, `approved`, `refused`,
    /// `expired` or `withdrawn`); absent for a version with no card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// That card's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    /// When that card was created, RFC 3339 in UTC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

/// A workflow's stored versions, newest first.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowVersions {
    pub items: Vec<WorkflowVersionItem>,
    /// The version new runs are pinned to; absent while none is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_version: Option<u64>,
}

/// What one workflow right lets happen.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRightKind {
    /// The workflow's steps call one MCP tool.
    Tool,
    /// One persona starts the workflow.
    Execute,
}

/// One right an approved workflow version holds beyond its persona's definition, held or
/// withdrawn by the owner.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowRightItem {
    pub workflow: String,
    /// The persona the workflow acts as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// `enabled`, `disabled` or `invalid`.
    pub state: String,
    /// The active version.
    pub version: u64,
    pub kind: WorkflowRightKind,
    /// `<server>/<tool>` for an MCP tool, `native:<tool>` for a native one, the allowed persona's
    /// id for execute.
    pub target: String,
    /// When the owner first approved a version asking for it (Unix milliseconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<i64>,
    /// The active version's steps that call the tool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// Whether the allowed persona also holds the workflow as a direct tool.
    pub pinned: bool,
    /// The workflow's runs not finished, of any version.
    pub unfinished_runs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn_at: Option<i64>,
    /// For execute, the persona's other active workflows that call this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub callers: Vec<WorkflowCaller>,
}

/// A workflow that calls another, by the steps that do.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowCaller {
    pub workflow: String,
    /// Its nested call steps.
    pub call_steps: Vec<String>,
    /// Its agent steps that list the called workflow as a tool.
    pub agent_steps: Vec<String>,
}

/// The tools one agent step was approved with. They belong to that version's definition, not to
/// a grant that can be withdrawn.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentStepTools {
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// `enabled`, `disabled` or `invalid`.
    pub state: String,
    /// The version holding the step: the active one, or one a run not finished is pinned to.
    pub version: u64,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<i64>,
    pub step: String,
    pub tools: Vec<String>,
}

/// A right the owner withdrew from a workflow and a pending proposal asks for again.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawnRight {
    pub kind: WorkflowRightKind,
    /// The right's name, as [`WorkflowRightItem::target`] gives it.
    pub target: String,
    /// When the owner withdrew it (Unix milliseconds).
    pub withdrawn_at: i64,
}

/// `POST /api/v1/admin/rights/workflows/{id}/withdraw` body.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRightWithdrawal {
    pub kind: WorkflowRightKind,
    pub target: String,
}

/// One saved allow rule.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RuleGrantItem {
    pub id: i64,
    /// The tool's name, or `external_directory` or `doom_loop`.
    pub action: String,
    /// The exact stored pattern; `*` alone stands for every use of the tool.
    pub pattern: String,
    /// `everyone` (every persona), `folder` (whoever works in `folder`), `agent` or
    /// `persona_folder` (one persona in its folder).
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The personas served now that the rule reaches.
    pub personas: Vec<String>,
    /// `always`, `manual` or `flow`.
    pub origin: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<String>,
    /// Active workflows whose tool step this rule may let run.
    pub affects: Vec<String>,
    /// Other listed rules that also match this rule's action for a persona it reaches: removing
    /// this one may leave the call allowed by them.
    pub covered_by: Vec<i64>,
}

/// `GET /api/v1/admin/rights`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RightsView {
    /// Whether the saved rules could be listed: false on a host serving no conversation.
    pub rules_available: bool,
    pub rules: Vec<RuleGrantItem>,
    pub workflows: Vec<WorkflowRightItem>,
    pub agent_tools: Vec<AgentStepTools>,
    /// The buttons of extensions that send without asking.
    pub extensions: Vec<crate::extension::ExtensionWaiver>,
}

/// `POST /api/v1/workflows/{id}/rollback` body: the stored version whose content is proposed
/// again as a new version. Any other field is malformed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRollbackRequest {
    pub version: u64,
}

/// A declared workflow output and its type.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OutputDeclaration {
    pub name: String,
    /// `boolean`, `integer`, `number` or `string`.
    #[serde(rename = "type")]
    pub kind: String,
}

/// One node of a workflow graph: the `trigger`, or a step named by its executor (`output`, ...).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    pub label: String,
}

/// An edge between two graph nodes; `label` names the branch it follows, if any.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// A workflow version drawn as a graph, computed by the server from its nested blocks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

/// One set of a workflow's cross-run memory: how many keys it holds and the last key added.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeenSet {
    pub set: String,
    pub count: u64,
    pub last_key: String,
}

/// One workflow with its active version's graph and declared outputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowDetail {
    #[serde(flatten)]
    pub item: WorkflowItem,
    /// SHA-256 of the active version's canonical definition.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph: Option<Graph>,
    pub outputs: Vec<OutputDeclaration>,
    /// Each set of the workflow's cross-run memory, ordered by set name; empty when none.
    #[serde(default)]
    pub seen: Vec<SeenSet>,
    /// Why it cannot run as it is, in the owner's words: an extension it calls no longer fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// A run as its list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunItem {
    pub id: String,
    pub workflow_id: String,
    /// The workflow version this run is pinned to; absent while it is held.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition_version: Option<u64>,
    /// `held`, `queued`, `running`, `waiting`, `succeeded`, `failed`, `timed_out`, `stopped` or
    /// `cancelled`.
    pub state: String,
    /// The kind and version of the event that started the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_kind: Option<String>,
    /// When that event occurred.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// `failure`, `timeout`, `revoked` or `outside_service_unavailable` for a failed run.
    /// `cancelled_by_owner` from the moment the owner asks to cancel the run: a `cancelled` run
    /// without it was ended by the run that called it or by its workflow's retirement.
    /// `home_restored` for a run the first start of a restored home stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_cause: Option<String>,
    /// The owner started it before its hour. Absent unless true.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_hand: bool,
    /// An unfinished run asked to stop: the step under way ends first. Absent unless true.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cancel_requested: bool,
    /// A running run whose claim expired more than five minutes ago, or that has no claim at
    /// all: no worker is advancing it. Absent unless true.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stalled: bool,
    /// When the retention purge erased this run's detail. Its step results and outputs no longer
    /// exist, which never means it had none. Absent for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_erased_at: Option<String>,
}

/// What cancelling a run would act on now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunCancellation {
    /// The run's state, as [`RunItem::state`].
    pub state: String,
    /// The run was already asked to stop: asking again changes nothing.
    pub cancel_requested: bool,
    /// One French sentence per consequence.
    pub sentences: Vec<String>,
    /// `run_finished` when the run has ended, the code the cancellation would get; else `null`.
    pub refusal: Option<String>,
}

/// An accepted cancellation: the run as it leaves it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunCancelled {
    /// `cancelled` when the run ended at once.
    pub state: String,
    /// The run ends at its next step boundary.
    pub cancel_requested: bool,
}

/// Token counts reported for a model call; missing counts remain unknown.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
/// One finished node of a run's path. Its input and result are not shown.
pub struct PathStep {
    pub node_id: String,
    pub iteration: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ModelUsage>,
    /// Validated declared branch for a completed decision node, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// The stable code of the failure that ended the run at this node, when this is the node that
    /// failed: a task refusal (`task_not_found`, ...) or a transform failure (`transform_error`,
    /// `transform_time_limit`, ...). Never a message, never the step's input. Absent for a node
    /// that simply ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// This step had nothing to choose from: no question was asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nothing_found: bool,
    /// This step's question was ignored or expired: the run went on without his agreement.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unanswered: bool,
}

/// A declared output a run wrote, with its schema-typed value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunOutput {
    pub name: String,
    pub value: Value,
    /// When the event that triggered the run occurred.
    pub triggering_time: String,
    /// Who the value comes from: `external` when the run was started by outside data.
    pub provenance: Provenance,
}

/// One effect a run started, with its outcome. An empty list means nothing left the assistant.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunEffect {
    pub node_id: String,
    pub iteration: u64,
    pub attempt: u64,
    /// `read`, `idempotent` or `non_idempotent`.
    pub class: String,
    /// `intent`, `dispatching`, `sent`, `failed`, `refused` or `unknown`.
    pub state: String,
    /// The incident task created when this effect's outcome is unknown; absent otherwise.
    /// Read the task by this id to inspect the recovery incident.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident_task_id: Option<String>,
    /// The step kept only the beginning of the tool's text, as its definition says; omitted when
    /// it did not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_truncated: bool,
    /// A `fetch` refused because no written rule lets it reach its address: the pattern of the
    /// `fetch` rule that would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needed_rule: Option<String>,
}

/// One run with its path, outputs and effects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunDetail {
    #[serde(flatten)]
    pub item: RunItem,
    /// Finished nodes in the order they committed.
    pub path: Vec<PathStep>,
    /// Some nodes were left out of `path` by its size bound.
    pub truncated: bool,
    pub outputs: Vec<RunOutput>,
    pub effects: Vec<RunEffect>,
    /// The step this run was refused at because the owner had withdrawn the right it needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_withdrawn: Option<String>,
}

/// `GET /api/v1/workflows` query.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// `GET /api/v1/runs` query. Filters are equality on fields of the list item.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunQuery {
    pub workflow: Option<String>,
    pub state: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// How the caller of `GET /api/v1/session` is authenticated.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case")]
pub enum Session {
    /// A paired browser, until `expires_at`. `timezone` is the owner's zone, in which the page dates
    /// tasks and reminders as the host does.
    Cookie {
        expires_at: String,
        timezone: String,
    },
    /// The service's read-only bearer token.
    Bearer,
    /// Authentication is off: whoever reaches the host is the owner.
    NoAuthentication { timezone: String },
}

/// `POST /api/v1/pair/exchange` body.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairExchange {
    pub code: String,
}

/// `GET /api/v1/sign-in`: the ways a browser can sign in now, and nothing about the account.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SignInWays {
    pub ways: Vec<SignInWay>,
}

/// One way to sign in; one that needs more than its name to be shown carries it here.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignInWay {
    /// A single-use pairing link: always open.
    Link,
    Password,
    /// The owner's OpenID Connect provider, under the name the owner gave it.
    Oidc {
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

/// `POST /api/v1/sign-in/oidc`, or `/api/v1/admin/sign-in/oidc/link`: where the page sends the
/// browser.
#[derive(Clone, Debug, Serialize)]
pub struct OidcDeparture {
    pub location: String,
}

/// `POST /api/v1/sign-in/password` body. No `Debug`, so that it cannot be logged by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordSignIn {
    pub email: String,
    pub password: String,
}

/// A scheduled task as it is asked for: `persona`'s turn on `goal`, in `in_minutes` or `at` (an
/// RFC 3339 instant), then every `every_minutes` when given (alone: first one interval from now).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewMission {
    pub persona: String,
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u64>,
}

/// What Bosco prepared and the owner settles.
#[derive(Clone, Debug, Serialize)]
pub struct ProposalItem {
    pub id: String,
    pub kind: String,
    /// What accepting creates or changes; none when each acceptance makes a new thing.
    pub target: Option<String>,
    /// `open`, `accepted`, `refused` or `replaced`.
    pub state: String,
    pub summary: String,
    pub persona: Option<String>,
    pub conversation: Option<String>,
    /// What the host shows and applies; its own.
    #[serde(skip)]
    pub content: String,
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub status: u16,
    pub title: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<Diagnostic>,
    /// For a refused card answer, the card as it is now: who answered first and how, its
    /// expiry, or the card that replaced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Box<CardItem>>,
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
                wait_reason: None,
                waiting_pairs: None,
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
                started_by: None,
                board_start: None,
                auto_start: false,
                result_request: false,
                after: vec![],
                agent: None,
                revision: 3,
            },
            required_rights: vec![],
            evidence: vec![],
            data: None,
            result: None,
            waiting_for: None,
            block_reason: None,
            wake_reason: None,
            interruption: None,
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
    fn task_item_serializes_the_automatic_start_request_only_when_set() {
        let base = json!({
            "id": "t", "title": "Pay EDF", "description": "", "kind": "task", "category": "bills",
            "state": "todo", "assignee": {"kind": "persona", "id": "shopper"},
            "creator": {"kind": "workflow", "id": "budget"}, "provenance": "workflow",
            "revision": 0
        });
        let item: TaskItem = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), base);
        let mut marked = base.clone();
        marked["auto_start"] = json!(true);
        let item: TaskItem = serde_json::from_value(marked.clone()).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), marked);
        let mut cleared = marked.clone();
        cleared["auto_start"] = json!(false);
        let item: TaskItem = serde_json::from_value(cleared).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), base);
    }

    #[test]
    fn task_item_serializes_the_result_request_only_when_set() {
        let base = json!({
            "id": "t", "title": "Pay EDF", "description": "", "kind": "task", "category": "bills",
            "state": "todo", "assignee": {"kind": "owner"}, "creator": {"kind": "persona", "id": "coordinator"},
            "provenance": "persona", "revision": 0
        });
        let item: TaskItem = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), base);
        let mut marked = base.clone();
        marked["result_request"] = json!(true);
        let item: TaskItem = serde_json::from_value(marked.clone()).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), marked);
        let mut cleared = marked.clone();
        cleared["result_request"] = json!(false);
        let item: TaskItem = serde_json::from_value(cleared).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), base);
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

    #[test]
    fn run_effect_omits_an_absent_incident_link() {
        let effect = RunEffect {
            node_id: "send".into(),
            iteration: 0,
            attempt: 0,
            class: "non_idempotent".into(),
            state: "sent".into(),
            incident_task_id: None,
            text_truncated: false,
            needed_rule: None,
        };
        assert_eq!(
            serde_json::to_value(effect).unwrap(),
            json!({
                "node_id": "send", "iteration": 0, "attempt": 0,
                "class": "non_idempotent", "state": "sent"
            })
        );
    }
}
