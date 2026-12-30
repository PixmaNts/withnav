//! One adapter for the personas' tools: each declares its name, approval, schema, optional
//! refusal before any question and one short function that reads its typed arguments and
//! answers. The harness [`Tool`] envelope is written once here. The permission rules and the
//! refusals checked before a question stay with their owners.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use bosco_engine::Engine;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use withnav_harness::error::ToolError;
use withnav_harness::session::{SessionId, StartedSession};
use withnav_harness::tools::{Approval, Tool, ToolContext, ToolResult};

use crate::introspection::HostCell;
use crate::persona_host::HostCore;

/// Why a call answered no value: the code and the words the model reads.
pub(crate) struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_arguments", message)
    }
}

/// Why a handler returned nothing: a refusal the model reads, or a cancelled call.
pub(crate) enum Failure {
    Refused(Refusal),
    Cancelled,
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// A JSON value as the text the model reads.
pub(crate) fn ok_json(value: Value) -> ToolResult {
    ToolResult::ok(value.to_string())
}

pub(crate) fn host(cell: &HostCell) -> Result<Arc<HostCore>, Refusal> {
    cell.get()
        .and_then(Weak::upgrade)
        .ok_or_else(|| Refusal::new("unavailable", "Bosco is stopping"))
}

/// The host and the conversation a Bosco tool runs in.
#[derive(Clone)]
pub(crate) struct HostSession {
    pub host: HostCell,
    pub session: SessionId,
}

impl HostSession {
    pub(crate) fn new(host: &HostCell, session: &StartedSession) -> Self {
        Self {
            host: host.clone(),
            session: session.id,
        }
    }

    pub(crate) fn upgrade(&self) -> Result<Arc<HostCore>, Refusal> {
        host(&self.host)
    }

    pub(crate) fn conversation(&self) -> String {
        self.session.to_string()
    }
}

/// The host, the engine and the conversation one of Bosco's tools runs in.
#[derive(Clone)]
pub(crate) struct HostEngine {
    pub host: HostCell,
    pub engine: Engine,
    pub session: SessionId,
}

impl HostEngine {
    pub(crate) fn new(host: &HostCell, engine: &Engine, session: &StartedSession) -> Self {
        Self {
            host: host.clone(),
            engine: engine.clone(),
            session: session.id,
        }
    }

    pub(crate) fn upgrade(&self) -> Result<Arc<HostCore>, Refusal> {
        host(&self.host)
    }
}

/// Refuses any argument for a tool that takes none.
pub(crate) fn no_args(tool: &str, args: &Value) -> Result<(), Refusal> {
    if args.as_object().is_none_or(|a| !a.is_empty()) {
        return Err(Refusal::invalid(format!("{tool} takes no argument")));
    }
    Ok(())
}

/// Reads `args` as `T`, or says which field is wrong.
pub(crate) fn parse<T: DeserializeOwned>(args: Value) -> Result<T, Refusal> {
    serde_json::from_value(args).map_err(|error| Refusal::invalid(error.to_string()))
}

/// Reads `args` as `T`, naming the tool in the refusal.
pub(crate) fn parse_named<T: DeserializeOwned>(tool: &str, args: Value) -> Result<T, Refusal> {
    parse(args).map_err(|refusal| Refusal::invalid(format!("{tool}: {}", refusal.message)))
}

pub(crate) type Boxed<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// One tool: its declaration and the function that runs it on the state `S`.
type Runner<S> =
    dyn Fn(S, Value, CancellationToken) -> Boxed<Result<ToolResult, Failure>> + Send + Sync;

pub(crate) struct Adapter<S> {
    name: String,
    approval: Approval,
    only_reads: bool,
    schema: Value,
    refusal: Option<fn(&S, &Value) -> Option<Refusal>>,
    /// Run before the cancellation check, for a tool that must consume what its dispatch noted.
    before: Option<fn(&S)>,
    state: S,
    run: Box<Runner<S>>,
}

pub(crate) fn adapter<S, F, Fut>(
    state: S,
    name: &str,
    approval: Approval,
    schema: Value,
    refusal: Option<fn(&S, &Value) -> Option<Refusal>>,
    before: Option<fn(&S)>,
    run: F,
) -> Adapter<S>
where
    S: Clone + Send + Sync + 'static,
    F: Fn(S, Value, CancellationToken) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ToolResult, Failure>> + Send + 'static,
{
    Adapter {
        name: name.to_owned(),
        approval,
        only_reads: false,
        schema,
        refusal,
        before,
        state,
        run: Box::new(move |state, args, cancel| Box::pin(run(state, args, cancel))),
    }
}

impl<S: Clone + Send + Sync + 'static> Adapter<S> {
    /// The tool, which says whether its calls change nothing.
    pub(crate) fn tool(self, only_reads: bool) -> Box<dyn Tool> {
        Box::new(Self { only_reads, ..self })
    }
}

/// A tool that reads what Bosco holds: nobody is asked, and a call may be made again.
macro_rules! reading {
    ($state:expr, $name:expr, $schema:expr, $run:path $(,)?) => {
        crate::tools::adapter(
            $state,
            $name,
            withnav_harness::tools::Approval::Unasked,
            $schema,
            None,
            None,
            move |s, a, _| $run(s, a),
        )
        .tool(true)
    };
}

macro_rules! unasked {
    ($state:expr, $name:expr, $schema:expr, $run:path $(,)?) => {
        crate::tools::adapter(
            $state,
            $name,
            withnav_harness::tools::Approval::Unasked,
            $schema,
            None,
            None,
            move |s, a, _| $run(s, a),
        )
        .tool(false)
    };
}

macro_rules! decided {
    ($state:expr, $name:expr, $schema:expr, $run:path $(,)?) => {
        crate::tools::adapter(
            $state,
            $name,
            withnav_harness::tools::Approval::Decided,
            $schema,
            None,
            None,
            move |s, a, _| $run(s, a),
        )
        .tool(false)
    };
}

macro_rules! refusing {
    ($state:expr, $name:expr, $schema:expr, $refusal:path, $run:path $(,)?) => {
        crate::tools::adapter(
            $state,
            $name,
            withnav_harness::tools::Approval::Decided,
            $schema,
            Some($refusal),
            None,
            move |s, a, _| $run(s, a),
        )
        .tool(false)
    };
}

macro_rules! guarded {
    ($state:expr, $name:expr, $approval:expr, $only_reads:expr, $schema:expr, $refusal:expr, $before:expr, $run:path $(,)?) => {
        crate::tools::adapter($state, $name, $approval, $schema, $refusal, $before, $run)
            .tool($only_reads)
    };
}

pub(crate) use {decided, guarded, reading, refusing, unasked};

impl<S: Clone + Send + Sync> Tool for Adapter<S> {
    fn approval(&self) -> Approval {
        self.approval
    }

    fn only_reads(&self) -> bool {
        self.only_reads
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn schema(&self) -> Value {
        self.schema.clone()
    }

    fn refusal<'a>(
        &'a self,
        args: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Option<ToolResult>> + Send + 'a>> {
        Box::pin(async move {
            self.refusal
                .and_then(|refusal| refusal(&self.state, args))
                .map(|refusal| ToolResult::error(refusal.code, refusal.message))
        })
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(before) = self.before {
                before(&self.state);
            }
            if cancel.is_cancelled() {
                return Err(ToolError::Canceled);
            }
            let state = self.state.clone();
            match (self.run)(state, args, cancel).await {
                Ok(result) => Ok(result),
                Err(Failure::Refused(refusal)) => {
                    Ok(ToolResult::error(refusal.code, refusal.message))
                }
                Err(Failure::Cancelled) => Err(ToolError::Canceled),
            }
        })
    }
}
