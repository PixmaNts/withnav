//! A workflow definition read into types. The canonical text stays the accepted version: these
//! types only read it. Reading refuses an unknown or missing field and a value of the wrong shape;
//! what a definition means is checked by the validator.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::de::{self, Error as _, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::rights::NATIVE_SERVER;
use crate::api::web::Diagnostic;
use crate::canonical::pointer;
use crate::n0::schema;

/// The steps of the workflow, of an arm or of a loop's body, in the order they run.
pub type Block = Vec<Step>;

/// The values a step computes, by name, each an N0 expression.
pub type Expressions = BTreeMap<String, String>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    #[serde(rename = "lang")]
    _lang: IgnoredAny,
    #[serde(rename = "kind")]
    _kind: WorkflowKind,
    pub id: String,
    pub persona: String,
    pub mode: Mode,
    #[serde(rename = "sensitivity")]
    _sensitivity: Sensitivity,
    /// The right to send this workflow's questions to the owner's Telegram.
    #[serde(default)]
    pub ask_on_telegram: bool,
    pub inputs: Vec<String>,
    pub callable: Option<Callable>,
    pub subscribe: Vec<Subscription>,
    pub limits: Limits,
    pub outputs: BTreeMap<String, OutputDecl>,
    pub steps: Block,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum WorkflowKind {
    Workflow,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sensitivity {
    Private,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Parallel,
    Queued,
}

/// Who may run the workflow as a tool, and the arguments it takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Callable {
    pub description: String,
    pub input: ResultSchema,
    pub allow: Vec<String>,
    #[serde(default)]
    pub pin: Vec<String>,
}

/// One thing that starts the workflow. Only the fields its event kind names are accepted; the
/// validator says which.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    pub event: String,
    pub at: Option<String>,
    /// Written by the `kanban.owner_done@1` subscriptions of an earlier version, whose stored
    /// definitions must still read; refused in a new one.
    pub task_id: Option<String>,
    pub revision: Option<u64>,
    pub expression: Option<String>,
    pub timezone: Option<String>,
    pub catch_up: Option<String>,
}

impl Subscription {
    /// The event kind and its version, when [`Self::event`] is written `kind@version`.
    pub fn kind_version(&self) -> Option<(&str, i64)> {
        let (kind, version) = self.event.rsplit_once('@')?;
        Some((kind, version.parse().ok()?))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub allowance_s: NonZeroU64,
    pub runs_per_day: Option<i64>,
}

/// An output the workflow declares and a step writes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputDecl {
    #[serde(rename = "type")]
    pub kind: Primitive,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Primitive {
    Boolean,
    Integer,
    Number,
    String,
}

impl Primitive {
    pub fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::String => "string",
        }
    }

    pub fn ty(self) -> schema::Type {
        match self {
            Self::Boolean => schema::Type::Bool,
            Self::Integer => schema::Type::Int,
            Self::Number => schema::Type::Number,
            Self::String => schema::Type::Str,
        }
    }
}

/// The JSON Schema of a result: a primitive, an array, or an object of declared properties, and
/// nothing else a schema could say.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(try_from = "Value")]
pub struct ResultSchema(Value);

impl Deref for ResultSchema {
    type Target = Value;

    fn deref(&self) -> &Value {
        &self.0
    }
}

impl TryFrom<Value> for ResultSchema {
    type Error = serde_json::Error;

    fn try_from(declared: Value) -> Result<Self, Self::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
        #[allow(dead_code)]
        enum Closed {
            Boolean {},
            Integer {},
            Number {},
            String {},
            Array {
                items: Box<Closed>,
            },
            Object {
                properties: BTreeMap<std::string::String, Closed>,
                #[serde(default)]
                required: Vec<std::string::String>,
            },
        }
        Closed::deserialize(&declared)?;
        Ok(Self(declared))
    }
}

#[derive(Debug)]
pub struct Step {
    pub id: String,
    pub kind: StepKind,
}

/// What a step does, named by the key that holds its fields.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// Read from the step's own `if`, `then` and `else`.
    #[serde(skip_deserializing)]
    If(Branch),
    Decide(Decide),
    Loop(Loop),
    Ask(Ask),
    Tool(Tool),
    Agent(Agent),
    Transform(Transform),
    Task(Task),
    FindTasks(FindTasks),
    Seen(Seen),
    Output(#[serde(deserialize_with = "non_empty")] Expressions),
    Call(Call),
    Schedule(Schedule),
}

impl StepKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::If(_) => "if",
            Self::Decide(_) => "decide",
            Self::Loop(_) => "loop",
            Self::Ask(_) => "ask",
            Self::Tool(_) => "tool",
            Self::Agent(_) => "agent",
            Self::Transform(_) => "transform",
            Self::Task(_) => "task",
            Self::FindTasks(_) => "find_tasks",
            Self::Seen(_) => "seen",
            Self::Output(_) => "output",
            Self::Call(_) => "call",
            Self::Schedule(_) => "schedule",
        }
    }

    fn read(mut fields: Map<String, Value>) -> Result<Self, serde_json::Error> {
        if fields.contains_key("if") {
            return serde_path_to_error::deserialize(Value::Object(fields))
                .map(Self::If)
                .map_err(serde_json::Error::custom);
        }
        // A `decide` step names its model beside `decide`, not inside it.
        let model = fields.remove("model");
        if fields.len() != 1 {
            let found: Vec<&str> = fields.keys().map(String::as_str).collect();
            return Err(serde_json::Error::custom(format!(
                "a step holds its `id` and one kind, found {found:?}"
            )));
        }
        let mut kind = serde_path_to_error::deserialize(Value::Object(fields))
            .map_err(serde_json::Error::custom)?;
        match (&mut kind, model) {
            (_, None) => {}
            (Self::Decide(decide), Some(model)) => decide.model = String::deserialize(model)?,
            _ => return Err(serde_json::Error::custom("unknown field `model`")),
        }
        Ok(kind)
    }
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut fields = Map::<String, Value>::deserialize(deserializer)?;
        let Some(Value::String(id)) = fields.remove("id") else {
            return Err(D::Error::custom("a step needs a text `id`"));
        };
        let kind = StepKind::read(fields)
            .map_err(|error| D::Error::custom(format!("step `{id}`: {error}")))?;
        Ok(Self { id, kind })
    }
}

/// An `if` step: `then` runs when the condition is true, `else` when it is false.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    #[serde(rename = "if")]
    pub condition: String,
    #[serde(deserialize_with = "non_empty")]
    pub then: Block,
    #[serde(rename = "else")]
    pub otherwise: Block,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    #[serde(skip)]
    pub model: String,
    pub question: String,
    #[serde(default)]
    pub arguments: Expressions,
    /// The arm of each answer, `unsure` among them.
    pub answers: BTreeMap<String, Block>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Loop {
    pub over: String,
    #[serde(deserialize_with = "between::<_, 1, 100>")]
    pub max: u32,
    #[serde(rename = "as")]
    pub binding: String,
    #[serde(rename = "do", deserialize_with = "non_empty")]
    pub body: Block,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub context: String,
    pub options: Option<Vec<String>>,
    pub choose: Option<Choose>,
    pub on_answer: BTreeMap<String, Block>,
    pub on_refused: Block,
}

/// A list the owner picks one item of: where it comes from and which fields of an item are shown.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choose {
    pub from: String,
    pub title: String,
    pub text: Option<String>,
    pub value: Option<String>,
    pub url: Option<String>,
}

impl Choose {
    /// Each role of a shown item with the field of the list's items that fills it.
    pub fn shown(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("title", Some(&self.title)),
            ("text", self.text.as_ref()),
            ("value", self.value.as_ref()),
            ("url", self.url.as_ref()),
        ]
        .into_iter()
        .filter_map(|(role, field)| Some((role, field?.as_str())))
    }
}

/// One call of a tool, MCP or native.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Value")]
pub struct Tool {
    /// The MCP server or app, or [`NATIVE_SERVER`] for a native tool.
    pub server: String,
    pub name: String,
    pub access: Option<String>,
    pub takes: Option<Map<String, Value>>,
    pub arguments: Expressions,
    pub answer: Answer,
    /// The `tool` object as written, which a host checks its app against.
    pub declared: Value,
}

/// What a tool step keeps of the answer.
#[derive(Debug)]
pub enum Answer {
    Fields(BTreeMap<String, ResultSchema>),
    Text(TextAnswer),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextAnswer {
    pub max_bytes: i64,
    /// `refuse` or `truncate`.
    pub too_long: String,
}

impl TryFrom<Value> for Tool {
    type Error = String;

    fn try_from(declared: Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Written {
            native: Option<String>,
            server: Option<String>,
            name: Option<String>,
            access: Option<String>,
            takes: Option<Map<String, Value>>,
            arguments: Expressions,
            result: Option<BTreeMap<String, ResultSchema>>,
            text: Option<TextAnswer>,
        }
        let written = Written::deserialize(&declared).map_err(|error| error.to_string())?;
        let native = written.native.is_some();
        let (server, name) = match (written.native, written.server, written.name) {
            (Some(name), None, None) if written.access.is_none() && written.takes.is_none() => {
                (NATIVE_SERVER.to_owned(), name)
            }
            (None, Some(server), Some(name)) if !server.is_empty() => (server, name),
            _ => return Err("a tool is named by `native`, or by `server` and `name`".into()),
        };
        let answer = match (written.result, written.text) {
            (None, Some(text)) => Answer::Text(text),
            (Some(fields), None) if !native && !fields.is_empty() => Answer::Fields(fields),
            _ => {
                return Err(
                    "a tool step declares one of `result`, with fields, or `text`; a native tool answers with text"
                        .into(),
                );
            }
        };
        Ok(Self {
            server,
            name,
            access: written.access,
            takes: written.takes,
            arguments: written.arguments,
            answer,
            declared,
        })
    }
}

/// A bounded run of the workflow's own persona.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub goal: String,
    pub arguments: Expressions,
    pub tools: Vec<String>,
    #[serde(deserialize_with = "between::<_, 1, 40>")]
    pub max_turns: u32,
    pub max_output_tokens: i64,
    pub timeout_s: i64,
    pub result: Option<ResultSchema>,
}

/// One sandboxed program run by the N1 worker.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transform {
    pub program: String,
    pub arguments: Expressions,
    #[serde(deserialize_with = "non_empty")]
    pub result: BTreeMap<String, ResultSchema>,
    #[serde(default)]
    pub limits: TransformLimits,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformLimits {
    pub cpu_ms: Option<NonZeroU64>,
    pub memory_bytes: Option<NonZeroU64>,
    pub output_bytes: Option<NonZeroU64>,
}

/// A task step creates a task, finds the one a few fields select, or moves a task it names.
#[derive(Debug, Deserialize)]
#[serde(try_from = "WrittenTask")]
pub enum Task {
    Create(Create),
    Find(Criteria),
    Update(Update),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrittenTask {
    create: Option<Create>,
    find: Option<Criteria>,
    update: Option<String>,
    state: Option<String>,
    revision: Option<String>,
    result: Option<String>,
}

impl TryFrom<WrittenTask> for Task {
    type Error = &'static str;

    fn try_from(task: WrittenTask) -> Result<Self, Self::Error> {
        match (
            task.create,
            task.find,
            task.update,
            task.state,
            task.revision,
            task.result,
        ) {
            (Some(create), None, None, None, None, None) => Ok(Self::Create(create)),
            (None, Some(find), None, None, None, None) => Ok(Self::Find(find)),
            (None, None, Some(task), Some(state), Some(revision), result) => {
                Ok(Self::Update(Update {
                    task,
                    state,
                    revision,
                    result,
                }))
            }
            _ => Err(
                "a task step is one of `create`, `find`, or `update` with `state` and `revision`",
            ),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// `owner` or `persona:<id>`.
    pub assignee: String,
    pub title: String,
    pub category: String,
    pub data: Expressions,
    pub waiting_for: Option<Expressions>,
    /// The predecessors the task waits for, each an expression giving a task id.
    pub after: Option<Vec<String>>,
    pub start: Option<Start>,
    pub send_result: Option<SendResult>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    Auto,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SendResult {
    Telegram,
}

/// The fields a lookup of tasks matches.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criteria {
    pub state: Option<String>,
    pub assignee: Option<String>,
    pub category: Option<String>,
    pub waiting_for: Option<Expressions>,
}

impl Criteria {
    /// The text fields named, each with its expression.
    pub fn fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("state", &self.state),
            ("assignee", &self.assignee),
            ("category", &self.category),
        ]
        .into_iter()
        .filter_map(|(name, field)| Some((name, field.as_deref()?)))
    }
}

/// A move of the task `task` names to `state`.
#[derive(Debug)]
pub struct Update {
    pub task: String,
    pub state: String,
    pub revision: String,
    pub result: Option<String>,
}

/// A search for tasks that goes on by how many it found.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Map<String, Value>")]
pub struct FindTasks {
    pub criteria: Criteria,
    pub none: Block,
    pub one: Block,
    pub several: Block,
}

impl TryFrom<Map<String, Value>> for FindTasks {
    type Error = serde_json::Error;

    fn try_from(mut fields: Map<String, Value>) -> Result<Self, Self::Error> {
        let mut arm = |name: &'static str| {
            let block = fields
                .remove(name)
                .ok_or_else(|| serde_json::Error::missing_field(name))?;
            Block::deserialize(block)
        };
        let (none, one, several) = (arm("none")?, arm("one")?, arm("several")?);
        Ok(Self {
            criteria: Criteria::deserialize(Value::Object(fields))?,
            none,
            one,
            several,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seen {
    pub set: String,
    pub key: String,
    pub mode: SeenMode,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SeenMode {
    Check,
    Add,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub workflow: String,
    pub arguments: Expressions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Schedule {
    InMinutes(#[serde(deserialize_with = "between::<_, 1, 43200>")] u32),
    At(String),
}

fn non_empty<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
    for<'a> &'a T: IntoIterator,
{
    let value = T::deserialize(deserializer)?;
    if (&value).into_iter().next().is_none() {
        return Err(de::Error::custom("must not be empty"));
    }
    Ok(value)
}

fn between<'de, D: Deserializer<'de>, const MIN: u32, const MAX: u32>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let number = u32::deserialize(deserializer)?;
    if !(MIN..=MAX).contains(&number) {
        return Err(de::Error::custom(format!("must be {MIN} to {MAX}")));
    }
    Ok(number)
}

/// Read a definition into `T`, or say which field, as a JSON Pointer, has not its shape.
pub(crate) fn read<'de, T: Deserialize<'de>>(definition: &'de Value) -> Result<T, Diagnostic> {
    serde_path_to_error::deserialize(definition).map_err(|error| {
        let mut path = String::new();
        for segment in error.path() {
            use serde_path_to_error::Segment;
            path = match segment {
                Segment::Seq { index } => pointer(&path, &index.to_string()),
                Segment::Map { key } => pointer(&path, key),
                Segment::Enum { variant } => pointer(&path, variant),
                Segment::Unknown => path,
            };
        }
        Diagnostic::new("schema", path, error.into_inner().to_string())
    })
}

impl Workflow {
    pub fn read(definition: &Value) -> Result<Self, Diagnostic> {
        read(definition)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    /// The fields, or the variants, `T` takes, as its refusal of an unknown one lists them.
    pub(crate) fn taken<T: DeserializeOwned>() -> String {
        let refused = serde_json::from_value::<T>(json!({ "?": 0 }))
            .err()
            .unwrap();
        let listed = refused
            .to_string()
            .split_once("expected ")
            .unwrap()
            .1
            .to_owned();
        listed
            .replace("one of ", "")
            .replace("` or `", " ")
            .replace(['`', ','], "")
    }

    /// A readable workflow definition holding `steps`.
    pub(crate) fn document(steps: Value) -> Value {
        json!({"lang": 1, "kind": "workflow", "id": "w", "persona": "budget", "mode": "parallel",
            "sensitivity": "private", "inputs": [], "subscribe": [], "limits": {"allowance_s": 1},
            "outputs": {}, "steps": steps})
    }

    pub(crate) fn of(steps: Value) -> Workflow {
        Workflow::read(&document(steps)).unwrap()
    }

    #[test]
    fn step_type_error_names_the_field() {
        let definition = document(json!([{"id": "x", "agent": {
            "goal": "test", "arguments": {}, "tools": [], "max_turns": 1,
            "max_output_tokens": 100, "timeout_s": "30"
        }}]));
        let error = Workflow::read(&definition).unwrap_err();
        assert!(error.message.contains("timeout_s"), "{error:?}");
    }

    /// A reminder, not a check of what is shown: these lists are written by hand. A new field needs
    /// its words in `crates/bosco/web/src/engine/proposed-definition.tsx`, then its name here.
    #[test]
    fn a_new_workflow_field_is_a_reminder_for_the_proposal_sheet() {
        for (taken, said) in [
            (
                taken::<Workflow>(),
                "lang kind id persona mode sensitivity ask_on_telegram inputs callable subscribe limits outputs steps",
            ),
            (taken::<Callable>(), "description input allow pin"),
            (
                taken::<Subscription>(),
                "event at task_id revision expression timezone catch_up",
            ),
            (
                taken::<StepKind>(),
                "decide loop ask tool agent transform task find_tasks seen output call schedule",
            ),
            (taken::<Branch>(), "if then else"),
            (taken::<Decide>(), "question arguments answers"),
            (taken::<Loop>(), "over max as do"),
            (
                taken::<Ask>(),
                "context options choose on_answer on_refused",
            ),
            (
                taken::<Tool>(),
                "native server name access takes arguments result text",
            ),
            (
                taken::<Agent>(),
                "goal arguments tools max_turns max_output_tokens timeout_s result",
            ),
            (taken::<Transform>(), "program arguments result limits"),
            (
                taken::<TransformLimits>(),
                "cpu_ms memory_bytes output_bytes",
            ),
            (
                taken::<WrittenTask>(),
                "create find update state revision result",
            ),
            (
                taken::<Create>(),
                "assignee title category data waiting_for after start send_result",
            ),
            (taken::<Criteria>(), "state assignee category waiting_for"),
            (taken::<Seen>(), "set key mode"),
            (taken::<Call>(), "workflow arguments"),
            (taken::<Schedule>(), "in_minutes at"),
        ] {
            assert_eq!(taken, said);
        }
    }
}
