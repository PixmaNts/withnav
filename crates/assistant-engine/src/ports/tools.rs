//! The host's MCP tools as a workflow's persona may call them: what the host says a tool is now,
//! and one call of it through the permit-gated actuator boundary.
//!
//! The host decides, at every call, whether the persona may call the tool (its live grants,
//! its tool ceiling, the permission rules); the engine decides whether the workflow's approved
//! version may ([`crate::store`]'s first effect commit). Nothing here says whether a tool
//! changes anything: the engine records every call as non-idempotent and never repeats one
//! whose outcome is unknown.

use std::time::Duration;

use serde_json::{Map, Value};

use super::actuator::Actuator;

/// One call of `name` on `server`, as `persona`, for `requester` (the run).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolRequest {
    pub persona: String,
    pub requester: String,
    pub server: String,
    pub name: String,
    pub arguments: Map<String, Value>,
    /// How long the call may take; the host gives up after it.
    pub timeout: Duration,
}

/// The server's answer: its structured content (bounded) and its own `isError`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolAnswer {
    pub structured: Option<Value>,
    pub is_error: bool,
}

/// Why a call did not happen or was refused by the server; never an unknown outcome. The first
/// three sent nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolFailure {
    /// The persona may not make this call now: its grant, a permission rule or its tool ceiling
    /// withholds it. Its reason.
    Refused(String),
    /// The tool cannot be reached now: its server is not connected or does not offer it, or
    /// the permission rules cannot be read. Its reason.
    Unavailable(String),
    /// The request itself is not one the host sends (its arguments exceed the bounds). Its
    /// reason.
    Invalid(String),
    /// The server refused the request with this JSON-RPC error code.
    Rejected(i32),
}

/// A tool as the host describes it now to a persona allowed to call it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolDescription {
    /// The input schema the server advertises, when it does.
    pub input_schema: Option<Value>,
}

/// The host's MCP tools. `describe` is read while a definition is checked (proposal and
/// approval), so it never waits on anything.
pub trait PersonaTools:
    Actuator<Request = ToolRequest, Response = ToolAnswer, Error = ToolFailure>
{
    /// `persona`'s tool `name` on `server`, if exactly one admitted tool is it and the persona
    /// is granted it now.
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription>;
}
