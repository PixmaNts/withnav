//! The host's MCP and read-only native tools as a workflow's persona may call them: what the host says a tool is now,
//! and one call of it through the permit-gated actuator boundary.
//!
//! The host decides, at every call, whether the persona may call the tool (its live grants,
//! its tool ceiling, the permission rules); the engine decides whether the workflow's approved
//! version may ([`crate::store`]'s first effect commit). The host also says whether a tool only reads
//! ([`PersonaTools::only_reads`]), as the tool itself does: the engine notes it with the call, and
//! repeats a call left without an answer only as `bosco_core::execution::EffectClass` allows.

use std::pin::Pin;
use std::time::Duration;

use bosco_core::definitions::blocks;
use bosco_core::definitions::workflow::{Step, StepKind};
use bosco_core::n0::{schema, value};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

use super::actuator::{Actuator, ActuatorFuture, EffectOutcome};
use crate::Permit;

/// One call of `name` on `server`, as `persona`, for `requester` (the run). `server` is
/// `bosco_core::definitions::rights::NATIVE_SERVER` for a native tool.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolRequest {
    pub persona: String,
    pub requester: String,
    pub server: String,
    pub name: String,
    /// For an app's tool, the `tool` object of the step the owner approved: what it may do,
    /// what each value it gives means and what it keeps of the answer.
    pub step: Option<Value>,
    pub arguments: Map<String, Value>,
    /// The call is noted as a read: the host sends it only to a tool that says so as it leaves.
    pub only_reads: bool,
    /// For a `fetch`, the sites the accepted definition writes in plain: its approval lets
    /// them be read.
    pub sites: BTreeSet<String>,
    /// How long the call may take; the host gives up after it.
    pub timeout: Duration,
}

/// The server's answer: its structured content (bounded) and its own `isError`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolAnswer {
    pub structured: Option<Value>,
    pub is_error: bool,
}

/// A tool's answer read as text: outside data, never parsed here.
#[derive(Clone, Debug, PartialEq)]
pub struct TextAnswer {
    /// The answer's text, which may be empty; `None` when it holds no text at all.
    pub text: Option<String>,
    /// The tool itself left part of its answer out (a listing limited to its first matches).
    pub cut: bool,
    pub is_error: bool,
}

/// Why a call did not happen, got no answer or was refused by the server; never an unknown
/// outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolFailure {
    /// The persona may not make this call now: its grant, a permission rule or its tool ceiling
    /// withholds it. Its reason.
    Refused(String),
    /// The persona may not reach this address until a `fetch` rule with this pattern is written.
    /// A redirect can meet it after a first page was asked for.
    NeedsRule(String),
    /// The tool cannot be reached now: its server is not connected or does not offer it, or
    /// the permission rules cannot be read. Its reason.
    Unavailable(String),
    /// A native `fetch` asked an outside service, or looked for it, and got no answer. Its reason.
    NoAnswer(String),
    /// The request itself is not one the host sends (its arguments exceed the bounds). Its
    /// reason.
    Invalid(String),
    /// The server refused the request with this JSON-RPC error code.
    Rejected(i32),
    /// An app no longer offers its tool as the step was written for it. Why, in the owner's
    /// words; nothing was read nor written.
    Unfit(String),
}

/// A tool as the host describes it now to a persona allowed to call it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolDescription {
    /// The input schema the server advertises, when it does.
    pub input_schema: Option<Value>,
}

/// The declared fields of `structured`, projected recursively onto each field's declared type
/// and nothing else; `None` when one is missing or of another type, or when the projected result
/// takes more than `max_bytes` serialised. Decoding then encoding back drops undeclared
/// properties at every depth before the size is measured, so outside text keeps only what the
/// definition declared.
pub fn declared_result(structured: &Value, declared: &Value, max_bytes: usize) -> Option<Value> {
    let fields = declared.as_object()?;
    let mut kept = Map::new();
    for (name, field) in fields {
        let value = structured.get(name)?;
        let ty = schema::from_schema(field).ok()?;
        let projected = value::Value::from_json(value, &ty).ok()?.to_json().ok()?;
        kept.insert(name.clone(), projected);
    }
    let kept = Value::Object(kept);
    (kept.to_string().len() <= max_bytes).then_some(kept)
}

/// Why the first step of `steps`, at any depth, whose app no longer offers the tool it was
/// written for cannot run.
pub(crate) fn first_unfit(tools: &dyn PersonaTools, steps: &[Step]) -> Option<String> {
    blocks::all(steps)
        .into_iter()
        .find_map(|step| match &step.kind {
            StepKind::Tool(tool) => tools.unfit(&tool.declared),
            _ => None,
        })
}

/// The end of a server's start ([`PersonaTools::ready`]).
pub type Ready<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// The host's tools. `describe` is read while a definition is checked (proposal and
/// approval), so it never waits on anything.
pub trait PersonaTools:
    Actuator<Request = ToolRequest, Response = ToolAnswer, Error = ToolFailure>
{
    /// `persona`'s tool `name` on `server`, if exactly one admitted tool is it and the persona
    /// is granted it now.
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription>;

    /// Waits for the tool's server when it is still starting: until then nothing is known of the
    /// tool, not even whether it only reads.
    fn ready<'a>(&'a self, _persona: &'a str, _server: &'a str, _name: &'a str) -> Ready<'a> {
        Box::pin(std::future::ready(()))
    }

    /// Whether the tool is known to change nothing: a call of it may then be made again, and what a
    /// question says of it otherwise is that it may act outside.
    fn only_reads(&self, _persona: &str, _server: &str, _name: &str) -> bool {
        false
    }

    /// Why the `tool` object of a step that calls an app cannot run as it is written, in the
    /// owner's words; `None` when it can, and for any other tool.
    fn unfit(&self, _tool: &Value) -> Option<String> {
        None
    }

    /// The same call as [`Actuator::perform`], under the same checks, read as text.
    fn perform_text(
        &self,
        _permit: Permit,
        _request: ToolRequest,
    ) -> ActuatorFuture<'_, TextAnswer, ToolFailure> {
        Box::pin(async {
            EffectOutcome::Failed(ToolFailure::Unavailable(
                "this host reads no tool's answer as text".into(),
            ))
        })
    }
}
