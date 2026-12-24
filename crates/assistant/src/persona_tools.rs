//! The engine's tools port over the running persona services: what a workflow's persona may
//! call now, and one call of it through that persona's own service
//! ([`crate::persona_host::PersonaHost::call_mcp_tool`]).
//!
//! The port holds the host weakly: the engine outlives nothing it is given, and the host's
//! services (whose hooks hold the engine) never keep themselves alive through it. Once the host
//! is gone every tool is unknown and every call is refused before anything is sent.
//!
//! A tool is described only when the persona's service admits exactly one tool of that name on
//! that server, under an unambiguous wire name, and the persona is granted it now: that exact
//! (server, tool) pair or its whole server in the definition in effect, and its wire name by
//! the grants the service's gate reads. The call itself checks everything again, live, and runs
//! only on a written `allow` rule. Every call is reported as non-idempotent: nothing about a
//! tool's effects is inferred from its name or metadata.
//!
//! A native tool is one of the closed list a workflow step may name, all of which only read. It is
//! called without a session: the persona's definition and grants must hold it now, its host gate
//! judges the call, a file outside the persona's folder is refused since the owner is not there to
//! allow it, and the permission rules decide as they do in a session, except that whatever would
//! ask the owner is refused. Its answer is always text.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use assistant_core::definitions::{rights::NATIVE_SERVER, validator::STEP_NATIVE_TOOLS};
use assistant_core::extension::WORKFLOW_SERVER;

use crate::extensions::Refused;
use assistant_engine::Permit;
use assistant_engine::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use assistant_engine::ports::tools::{
    PersonaTools, TextAnswer, ToolAnswer, ToolDescription, ToolFailure, ToolRequest,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::host::{GatePoint, GateQuery, GateVerdict, ToolGate};
use withnav_harness::error::ToolError;
use withnav_harness::mcp::{DirectOutcome, DirectText};
use withnav_harness::permission::decide::{
    self, ApprovedBy, Control, FlowAnswer, FlowQuery, Input, PermissionFlows, ProtectedCheck,
    Verdict,
};
use withnav_harness::permission::floor::{self, FloorContext};
use withnav_harness::permission::rules::{Rule, names_host};
use withnav_harness::permission::store::PermissionStore;
use withnav_harness::provider::ToolCall;
use withnav_harness::session::{AdmittedMcpTool, UnattendedRefusal};
use withnav_harness::tools::fetch::{FetchGuard, FetchTool, FetchVerdict, UNAVAILABLE};
use withnav_harness::tools::{Tool, ToolContext, ToolResult, ToolStatus};

use crate::grants::{Confinement, WorkflowGate};
use crate::persona_host::{GrantedMcpTool, HostCore, PersonaHost, service_composition};
use crate::personas::{FILE_TOOLS, Persona};

/// The port the host gives the engine ([`assistant_engine::Engine::set_tools`]).
pub(crate) struct HostTools {
    core: Weak<HostCore>,
}

impl HostTools {
    pub(crate) fn new(core: &Arc<HostCore>) -> Arc<Self> {
        Arc::new(Self {
            core: Arc::downgrade(core),
        })
    }
}

/// What the host finds of persona `id`'s tool `name` of `server` now.
enum Lookup {
    /// Granted, by the exact pair or the whole server, and admitted by the persona's service.
    Granted(Persona, AdmittedMcpTool),
    /// The persona's definition or grants do not grant this exact tool now.
    NotGranted,
    /// Granted, but its service does not offer it now (its server is not ready, or gone).
    NotAdmitted(Persona),
}

fn lookup(core: &HostCore, id: &str, server: &str, name: &str) -> Lookup {
    let roster = core.live.current();
    let Some(persona) = roster.persona(id).cloned() else {
        return Lookup::NotGranted;
    };
    // The pair, not only its wire name: `a`/`_b` and `a_`/`b` share `mcp__a___b`, and the
    // service may still admit a pair the owner has since replaced by the other.
    if !roster
        .definition(&persona)
        .is_some_and(|definition| definition.grants_mcp(server, name))
    {
        return Lookup::NotGranted;
    }
    let Some(admitted) = core
        .service(&persona)
        .and_then(|service| service.admitted_mcp_tool(server, name))
    else {
        return Lookup::NotAdmitted(persona);
    };
    let wire_granted = core
        .grants
        .granted(&persona)
        .is_ok_and(|names| names.contains(&admitted.wire))
        || core
            .grants
            .whole_servers(&persona)
            .is_ok_and(|servers| servers.contains(server));
    if wire_granted {
        Lookup::Granted(persona, admitted)
    } else {
        Lookup::NotGranted
    }
}

/// What the engine records of a refusal, with its kind: withheld (a grant, a rule, the
/// ceiling), unreachable (the server, the rules), or a request the host does not send.
pub(crate) fn failure(refusal: &UnattendedRefusal) -> ToolFailure {
    let reason = reason(refusal);
    match refusal {
        UnattendedRefusal::NotAdmitted
        | UnattendedRefusal::Unavailable
        | UnattendedRefusal::RulesUnavailable => ToolFailure::Unavailable(reason),
        UnattendedRefusal::InvalidArguments(_) => ToolFailure::Invalid(reason),
        UnattendedRefusal::OutsideCeiling
        | UnattendedRefusal::Gated(_)
        | UnattendedRefusal::Denied(_)
        | UnattendedRefusal::NotAllowed(_) => ToolFailure::Refused(reason),
    }
}

/// Why nothing was sent, without server text.
fn reason(refusal: &UnattendedRefusal) -> String {
    match refusal {
        UnattendedRefusal::NotAdmitted => "the persona's service does not admit this tool".into(),
        UnattendedRefusal::OutsideCeiling => "the persona's tool ceiling does not hold it".into(),
        UnattendedRefusal::Gated(reason) => reason.clone(),
        UnattendedRefusal::InvalidArguments(reason) => (*reason).into(),
        UnattendedRefusal::RulesUnavailable => "the permission rules could not be read".into(),
        UnattendedRefusal::Denied(message) => message.clone(),
        UnattendedRefusal::NotAllowed(reason) => {
            format!("no written allow rule covers this call: {reason}")
        }
        UnattendedRefusal::Unavailable => "the MCP server is not connected".into(),
    }
}

/// The native tool a workflow step may call under `name`: one of the closed list, never a tool
/// that writes or runs commands.
fn native_tool(name: &str) -> Option<Box<dyn Tool>> {
    use withnav_harness::tools::{glob, native};
    if !STEP_NATIVE_TOOLS.contains(&name) {
        return None;
    }
    match name {
        "read" => Some(Box::new(native::ReadTool)),
        "grep" => Some(Box::new(native::GrepTool)),
        "glob" => Some(Box::new(glob::GlobTool)),
        "fetch" => Some(Box::new(FetchTool::new())),
        _ => None,
    }
}

/// Nobody answers for the owner: what the written rules do not settle would be asked, and is
/// refused by the caller.
struct NoFlows;

impl PermissionFlows for NoFlows {
    fn flow<'a>(
        &'a self,
        _: &'a FlowQuery<'a>,
    ) -> std::pin::Pin<Box<dyn Future<Output = FlowAnswer> + Send + 'a>> {
        Box::pin(std::future::ready(FlowAnswer::ApplyRule))
    }

    fn protected_check<'a>(
        &'a self,
        _: &'a FlowQuery<'a>,
    ) -> std::pin::Pin<Box<dyn Future<Output = ProtectedCheck> + Send + 'a>> {
        Box::pin(std::future::ready(ProtectedCheck::Unavailable))
    }
}

/// `id`'s persona, if its definition and its live grants both hold the native tool `name` now.
fn native_holder(core: &HostCore, id: &str, name: &str) -> Option<Persona> {
    let roster = core.live.current();
    let persona = roster.persona(id)?.clone();
    let defined = roster
        .definition(&persona)
        .is_some_and(|definition| definition.tools.iter().any(|tool| tool == name));
    let granted = core
        .grants
        .granted(&persona)
        .is_ok_and(|names| names.contains(name));
    (defined && granted && core.is_running(&persona)).then_some(persona)
}

/// One native call being decided: who makes it, where its files are and what it names.
struct NativeCall<'a> {
    core: &'a HostCore,
    request: &'a ToolRequest,
    files: Arc<Confinement>,
    args: Value,
    /// The file or folder it names, every link followed.
    target: Option<PathBuf>,
}

impl NativeCall<'_> {
    /// The persona's tool ceiling and gate as they are now, then the rule that nobody is there to
    /// allow a file outside its folder.
    fn gate(&self, point: GatePoint) -> Result<Persona, ToolFailure> {
        let refused = |reason: String| Err(ToolFailure::Refused(reason));
        let name = &self.request.name;
        let Some(persona) = native_holder(self.core, &self.request.persona, name) else {
            return refused("the persona does not hold this native tool now".into());
        };
        let host = service_composition(
            &self.core.live.current(),
            &persona,
            Arc::clone(&self.core.grants),
            Some(Arc::clone(&self.files)),
        );
        if !host.permits(name) {
            return refused("the persona's tool ceiling does not hold it".into());
        }
        let query = GateQuery {
            session: &self.request.requester,
            agent: Some(persona.id()),
            point,
            call_id: None,
            tool: name,
            args: &self.args,
            target: self.target.as_deref(),
        };
        if let Some(reason) = host.refusal(&query) {
            return refused(reason);
        }
        match WorkflowGate(Arc::clone(&self.files)).check(&query) {
            GateVerdict::Run => Ok(persona),
            GateVerdict::Refuse(reason) => refused(reason),
        }
    }
}

/// Why the written rules do not let a call run with nobody to ask.
enum Withheld {
    Unreadable,
    /// A rule refuses it, or something no rule can allow.
    Refused(String),
    /// Only a question nobody can answer is left: no written rule covers it.
    NoRule(String),
}

/// The permission rules' own decision on one native call, as a session of the persona would get
/// it: the written rule that allows it, or none for a read inside the folder, which needs none.
async fn decide_unattended(
    core: &HostCore,
    persona: &Persona,
    requester: &str,
    (name, args, target): (&str, &Value, Option<&Path>),
) -> Result<Option<Rule>, Withheld> {
    let root = core.root(persona).ok_or(Withheld::Unreadable)?;
    let call = ToolCall {
        id: format!("unattended:{requester}"),
        name: name.to_owned(),
        args: args.clone(),
        args_valid: true,
    };
    let cx = FloorContext {
        workspace: root.clone(),
        config_dir: Some(core.dirs.config_dir.clone()),
        data_dir: Some(core.dirs.data_dir.clone()),
        home: std::env::var_os("HOME").map(PathBuf::from),
        ..FloorContext::default()
    };
    let (agent, bound) = (persona.id().to_owned(), target.map(Path::to_path_buf));
    let data_dir = core.dirs.data_dir.clone();
    // Another connection's write can hold the rule table: read it off the async threads.
    let (store, lookup, call, cx) = tokio::task::spawn_blocking(move || {
        let store = PermissionStore::open(&data_dir).ok()?;
        let lookup = decide::lookup(&Input {
            control: Control::Normal,
            call: &call,
            commands: &[],
            cx: &cx,
            store: Some(&store),
            agent: &agent,
            repeats: 1,
            validated: false,
            bound: bound.as_deref(),
        })
        .ok()?;
        Some((store, lookup, call, cx))
    })
    .await
    .ok()
    .flatten()
    .ok_or(Withheld::Unreadable)?;
    let rule = lookup.rule().cloned();
    let input = Input {
        control: Control::Normal,
        call: &call,
        commands: &[],
        cx: &cx,
        store: Some(&store),
        agent: persona.id(),
        repeats: 1,
        validated: false,
        bound: target,
    };
    let decision = decide::decide_with(&input, Ok(lookup), &NoFlows).await;
    let protected = decision.trace.floor.is_some();
    match decision.verdict {
        Verdict::Run {
            approved_by: ApprovedBy::Rule,
        } => Ok(rule),
        Verdict::Run { .. } => Err(Withheld::NoRule("no written rule allows it".into())),
        Verdict::Deny { message, .. } => Err(Withheld::Refused(message)),
        Verdict::AskCaptain { reason, .. } => {
            let reason = format!("it would ask the owner, who is not there: {reason}");
            Err(if rule.is_some() || protected {
                Withheld::Refused(reason)
            } else {
                Withheld::NoRule(reason)
            })
        }
    }
}

/// The written rules of `persona`, asked about each request of a `fetch` nobody attends.
struct WrittenRules {
    core: Arc<HostCore>,
    persona: Persona,
    requester: String,
    /// Whether the persona itself must still hold `fetch`: not for an agent step, whose approved
    /// version is the grant.
    held: bool,
}

impl FetchGuard for WrittenRules {
    fn check<'a>(&'a self, url: &'a str) -> futures_util::future::BoxFuture<'a, FetchVerdict> {
        Box::pin(async move {
            if self.held && native_holder(&self.core, self.persona.id(), "fetch").is_none() {
                return FetchVerdict::Refused("the persona does not hold fetch now".into());
            }
            let args = json!({"url": url});
            let call = ("fetch", &args, None);
            match decide_unattended(&self.core, &self.persona, &self.requester, call).await {
                Ok(rule) => FetchVerdict::Allowed {
                    names_host: rule
                        .zip(url.parse().ok())
                        .is_some_and(|(rule, url)| names_host(&rule.resource, &url)),
                },
                // A step's approved list is the consent to read the public web; an address that is
                // not public still needs a rule that names it.
                Err(Withheld::NoRule(_)) if !self.held => {
                    FetchVerdict::Allowed { names_host: false }
                }
                Err(Withheld::NoRule(_)) => FetchVerdict::NeedsRule,
                Err(Withheld::Refused(reason)) => FetchVerdict::Refused(reason),
                Err(Withheld::Unreadable) => {
                    FetchVerdict::Unavailable("the permission rules could not be read".into())
                }
            }
        })
    }
}

/// The `fetch` of an approved agent step: the version's own list of tools is its grant and reads
/// any public address; a written `deny` or `ask` rule still refuses.
pub(crate) fn agent_step_fetch(
    core: &Arc<HostCore>,
    persona: &Persona,
    requester: &str,
) -> Box<dyn Tool> {
    Box::new(FetchTool::guarded(Arc::new(WrittenRules {
        core: Arc::clone(core),
        persona: persona.clone(),
        requester: requester.to_owned(),
        held: false,
    })))
}

/// The most of an MCP answer a turn reads: the context of a research is many of them.
const STEP_ANSWER: usize = 16 << 10;

/// One MCP tool an approved agent step lists, for one turn of its persona. The version's card
/// named it, which is the consent; the persona must hold it at this call, and a written `deny`
/// or `ask` rule still refuses, since nobody is there to be asked.
struct StepTool {
    core: Weak<HostCore>,
    persona: Persona,
    requester: String,
    server: String,
    tool: String,
    /// Its name in a session.
    name: String,
    schema: Value,
    /// Raised for the step's observer when a call's outcome is unknown.
    unknown: Arc<AtomicBool>,
    /// The arguments of the calls that may have been done: never sent again.
    in_doubt: Mutex<Vec<Value>>,
}

/// The tool `name` of `server` as a step's turn offers it. One whose server does not answer is
/// still offered: the call says so, and the turn goes on.
pub(crate) async fn agent_step_mcp(
    core: &Arc<HostCore>,
    persona: &Persona,
    requester: &str,
    server: &str,
    name: &str,
    unknown: &Arc<AtomicBool>,
) -> Box<dyn Tool> {
    let service = core.service(persona);
    let mut admitted = service
        .as_ref()
        .and_then(|service| service.admitted_mcp_tool(server, name));
    if admitted.is_none()
        && let Some(service) = &service
    {
        // A server still starting, just after the host started.
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(10), service.wait_for_mcp()).await;
        admitted = service.admitted_mcp_tool(server, name);
    }
    let schema = service
        .as_ref()
        .and_then(|service| service.mcp_tool_schema(server, name));
    Box::new(StepTool {
        core: Arc::downgrade(core),
        persona: persona.clone(),
        requester: requester.to_owned(),
        server: server.to_owned(),
        tool: name.to_owned(),
        name: admitted.map_or_else(|| format!("mcp__{server}__{name}"), |tool| tool.wire),
        schema: schema.unwrap_or_else(|| {
            json!({"description": format!("{name} of the server {server}, which does not answer now"),
                "parameters": {"type": "object"}})
        }),
        unknown: Arc::clone(unknown),
        in_doubt: Mutex::default(),
    })
}

impl StepTool {
    async fn answer(&self, args: Value, cancel: &CancellationToken) -> Result<ToolResult, String> {
        let core = self.core.upgrade().ok_or("Bosco's personas are stopped")?;
        let admitted = match lookup(&core, self.persona.id(), &self.server, &self.tool) {
            Lookup::Granted(_, admitted) => admitted,
            Lookup::NotGranted => {
                return Err("you are not granted this tool now: go on without it".into());
            }
            Lookup::NotAdmitted(_) => {
                return Err("its server does not answer now: go on without it".into());
            }
        };
        let in_doubt = |calls: &Mutex<Vec<Value>>| {
            calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&args)
        };
        if !admitted.read_only && in_doubt(&self.in_doubt) {
            return Err("this same call may already have been done: do not repeat it".into());
        }
        let call = (admitted.wire.as_str(), &args, None);
        match decide_unattended(&core, &self.persona, &self.requester, call).await {
            // No rule says anything, or one allows it: the approved version's list is the consent.
            Ok(_) | Err(Withheld::NoRule(_)) => {}
            Err(Withheld::Refused(reason)) => {
                return Err(format!("a written rule refuses this call: {reason}"));
            }
            Err(Withheld::Unreadable) => return Err("the permission rules cannot be read".into()),
        }
        let (Some(service), Some(root)) = (core.service(&self.persona), core.root(&self.persona))
        else {
            return Err("you are not served now".into());
        };
        let arguments = args.as_object().cloned().unwrap_or_default();
        let outcome = service
            .call_mcp_consented(
                withnav_harness::session::UnattendedCall {
                    workspace: &root,
                    agent: self.persona.id(),
                    requester: &self.requester,
                    server: &self.server,
                    tool: &self.tool,
                    wire: &admitted.wire,
                    arguments,
                },
                cancel,
            )
            .await
            .map_err(|refusal| format!("nothing was sent: {}", reason(&refusal)))?;
        match outcome {
            DirectOutcome::Answered {
                structured,
                text,
                is_error,
                ..
            } => {
                let mut said = match structured {
                    Some(value) => value.to_string(),
                    None => text.map_or_else(String::new, |text| {
                        if text.cut {
                            format!("{}\n[cut here by Bosco]", text.text)
                        } else {
                            text.text
                        }
                    }),
                };
                if said.len() > STEP_ANSWER {
                    said.truncate(said.floor_char_boundary(STEP_ANSWER));
                    said.push_str("\n[cut here by Bosco: ask for less at once]");
                }
                Ok(if is_error {
                    ToolResult::error(
                        "tool_error",
                        format!("the tool answered with an error: {said}"),
                    )
                } else {
                    ToolResult::ok(said)
                })
            }
            DirectOutcome::NotSent => {
                Err("its server does not answer now: go on without it".into())
            }
            DirectOutcome::Rejected(code) => Err(format!(
                "the server refused the request ({code}): check the names of its arguments"
            )),
            DirectOutcome::Unknown(_) => {
                self.unknown.store(true, Ordering::SeqCst);
                // The owner may have replaced the server since the look above: the tool that was
                // called is the one of that name now, which may act.
                let reads_now = matches!(
                    lookup(&core, self.persona.id(), &self.server, &self.tool),
                    Lookup::Granted(_, now) if now.read_only
                );
                if admitted.read_only && reads_now {
                    return Err("no answer came: ask again or go on without it".into());
                }
                let mut calls = self.in_doubt.lock().unwrap_or_else(|e| e.into_inner());
                calls.push(args.clone());
                Err("no usable answer came: it may have been done, so do not repeat it; go on without it".into())
            }
        }
    }
}

impl Tool for StepTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn schema(&self) -> Value {
        self.schema.clone()
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move {
            Ok(self
                .answer(args, &cancel)
                .await
                .unwrap_or_else(|why| ToolResult::error("tool_unavailable", why)))
        })
    }
}

/// What the caller is told of a call the written rules withhold.
fn withheld(withheld: Withheld) -> ToolFailure {
    match withheld {
        Withheld::Refused(reason) | Withheld::NoRule(reason) => ToolFailure::Refused(reason),
        Withheld::Unreadable => {
            ToolFailure::Unavailable("the permission rules could not be read".into())
        }
    }
}

/// Whether the outside tool `wire` could be called now with `args`, nobody watching: granted to
/// `persona` by the exact pair, and covered by a written `allow` rule. Nothing is called.
pub(crate) async fn may_call_mcp(
    core: &Arc<HostCore>,
    persona: &Persona,
    server: &str,
    name: &str,
    wire: &str,
    args: &Value,
) -> Result<(), ToolFailure> {
    if !matches!(
        lookup(core, persona.id(), server, name),
        Lookup::Granted(..)
    ) {
        return Err(ToolFailure::Refused(
            "the persona is not granted this exact tool now".into(),
        ));
    }
    may_call_alone(core, persona, wire, args).await
}

/// Whether a written `allow` rule covers a call of `tool` with `args`, nobody watching. The rules
/// alone: the caller has checked that `persona` holds the tool. Nothing is called.
pub(crate) async fn may_call_alone(
    core: &Arc<HostCore>,
    persona: &Persona,
    tool: &str,
    args: &Value,
) -> Result<(), ToolFailure> {
    match decide_unattended(core, persona, "check", (tool, args, None)).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(ToolFailure::Refused("no written rule allows it".into())),
        Err(refusal) => Err(withheld(refusal)),
    }
}

/// Whether the native tool `request` names could be called now. Nothing is called.
pub(crate) async fn may_call_native(
    core: &Arc<HostCore>,
    request: &ToolRequest,
) -> Result<(), ToolFailure> {
    prepare_native(core, request, true).await.map(|_| ())
}

/// Calls the native tool `request` names once, if every check allows it now.
pub(crate) async fn call_native(
    core: &Arc<HostCore>,
    request: &ToolRequest,
) -> Result<TextAnswer, ToolFailure> {
    let refused = |reason: &str| ToolFailure::Refused(reason.into());
    let (tool, call) = prepare_native(core, request, false).await?;
    // Read again right before the call: a grant withdrawn during the decision stops it.
    let root = core
        .root(&call.gate(GatePoint::Dispatch)?)
        .ok_or_else(|| refused("the persona has no working folder"))?;
    let mut args = call.args.clone();
    // The tool opens the path that was judged, not the spelling, and checks again that it lies in
    // the only folder it is given.
    if let Some(target) = &call.target {
        args["path"] = json!(target);
    }
    let cx = ToolContext {
        binding: None,
        workspace: root.clone(),
        writable_roots: vec![root.clone()],
        readable_roots: vec![],
        secrets: None,
    };
    let cancel = CancellationToken::new();
    let _stop = cancel.clone().drop_guard();
    match tokio::time::timeout(request.timeout, tool.call(args, cancel, &cx)).await {
        Ok(Ok(result)) => native_answer(result),
        Ok(Err(ToolError::Denied { code, message })) if code.starts_with("invalid_") => {
            Err(ToolFailure::Invalid(message))
        }
        Ok(Err(ToolError::Denied { message, .. })) => Err(ToolFailure::Refused(message)),
        Ok(Err(ToolError::PathTraversal(_))) => {
            Err(refused("its path leaves the persona's folder"))
        }
        // The file is missing or unreadable: the tool ran and says so.
        Ok(Err(_)) => Ok(TextAnswer {
            text: None,
            cut: false,
            is_error: true,
        }),
        Err(_) => {
            let reason = "the native tool did not finish in time".into();
            Err(if request.name == "fetch" {
                ToolFailure::NoAnswer(reason)
            } else {
                ToolFailure::Unavailable(reason)
            })
        }
    }
}

/// The native tool `request` names and its judged call, once every check but the last allows it.
/// A `fetch` judges its addresses itself as it goes; `asking` judges the first one now.
async fn prepare_native<'a>(
    core: &'a Arc<HostCore>,
    request: &'a ToolRequest,
    asking: bool,
) -> Result<(Box<dyn Tool>, NativeCall<'a>), ToolFailure> {
    let refused = |reason: &str| ToolFailure::Refused(reason.into());
    let tool = native_tool(&request.name)
        .ok_or_else(|| refused("a workflow step calls no such native tool"))?;
    let persona = native_holder(core, &request.persona, &request.name)
        .ok_or_else(|| refused("the persona does not hold this native tool now"))?;
    let (Some(root), Some(files)) = (core.root(&persona), core.files(&persona)) else {
        return Err(refused("the persona has no working folder"));
    };
    let args = Value::Object(request.arguments.clone());
    let target = FILE_TOOLS
        .contains(&request.name.as_str())
        .then(|| {
            let spelled = match args.get("path").and_then(Value::as_str) {
                Some(path) => path.to_owned(),
                None if request.name == "read" => return None,
                None => root.to_string_lossy().into_owned(),
            };
            let cx = FloorContext {
                workspace: root.clone(),
                home: std::env::var_os("HOME").map(PathBuf::from),
                ..FloorContext::default()
            };
            floor::resolve_path(&spelled, &cx)
                .filter(|path| request.name != "read" || !path.is_dir())
        })
        .flatten();
    let call = NativeCall {
        core,
        request,
        files,
        args,
        target,
    };
    let persona = call.gate(GatePoint::Admission)?;
    let tool = if request.name == "fetch" {
        // Decided for each request it makes, the first included; whoever only asks is told now.
        if asking {
            let first = json!({"url": call.args["url"]});
            decide_unattended(core, &persona, &request.requester, ("fetch", &first, None))
                .await
                .map_err(withheld)?;
        }
        Box::new(FetchTool::guarded(Arc::new(WrittenRules {
            core: Arc::clone(core),
            persona,
            requester: request.requester.clone(),
            held: true,
        })))
    } else {
        let decided = (request.name.as_str(), &call.args, call.target.as_deref());
        decide_unattended(core, &persona, &request.requester, decided)
            .await
            .map_err(withheld)?;
        tool
    };
    Ok((tool, call))
}

/// A native result as a step reads it. A picture, or a page that sends to another site, comes with
/// a sentence for a model instead of the content asked for: a step would take it for the content,
/// so it counts as an error. A search, a listing or a page that left something out says so in its
/// metadata and is `cut`; an output cut at the tool's size is longer than any text a step may
/// declare. An address `fetch` was not allowed to reach is a refusal, not an answer, and a service
/// that did not answer it is an outage: neither is the workflow's failure.
fn native_answer(result: ToolResult) -> Result<TextAnswer, ToolFailure> {
    if let Some(error) = &result.error {
        if result.metadata[UNAVAILABLE] == true {
            return Err(ToolFailure::NoAnswer(
                "the outside service did not answer".into(),
            ));
        }
        match error.code.as_str() {
            "destination_refused" => {
                return Err(match result.metadata["needed_rule"].as_str() {
                    Some(rule) => ToolFailure::NeedsRule(rule.to_owned()),
                    None => ToolFailure::Refused(error.message.clone()),
                });
            }
            "rules_unavailable" => return Err(ToolFailure::Unavailable(error.message.clone())),
            _ => {}
        }
    }
    let cut = result.metadata["truncated"] == true || !result.metadata["partial"].is_null();
    Ok(TextAnswer {
        is_error: result.status != ToolStatus::Ok
            || !result.images.is_empty()
            || result.metadata["code"] == "redirect_cross_origin",
        cut,
        text: Some(result.output),
    })
}

impl Actuator for HostTools {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, request: &ToolRequest) -> EffectClass {
        if request.server.starts_with(WORKFLOW_SERVER) {
            EffectClass::Idempotent
        } else if request.server == NATIVE_SERVER {
            EffectClass::Read
        } else {
            EffectClass::NonIdempotent
        }
    }

    fn perform(
        &self,
        permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            if let Some(id) = request.server.strip_prefix(WORKFLOW_SERVER) {
                return self.call_extension(permit, id, &request).await;
            }
            self.call_mcp(permit, request, |answer| ToolAnswer {
                structured: answer.structured,
                is_error: answer.is_error,
            })
            .await
        })
    }
}

/// What an MCP server answered: its structured content and its text, each when it holds one.
struct McpAnswer {
    structured: Option<Value>,
    text: Option<DirectText>,
    is_error: bool,
}

impl HostTools {
    /// One call of an extension's tool for a step: its own data, never the outside.
    async fn call_extension(
        &self,
        permit: Permit,
        id: &str,
        request: &ToolRequest,
    ) -> EffectOutcome<ToolAnswer, ToolFailure> {
        let Some(core) = self.core.upgrade() else {
            let why = "Bosco's personas are stopped".to_owned();
            return EffectOutcome::Failed(ToolFailure::Unavailable(why));
        };
        let answer = core
            .extensions
            .workflow_call(id, request, permit.effect_key())
            .await;
        drop(permit);
        match answer {
            Ok(value) => EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(value),
                is_error: false,
            }),
            Err(Refused::Unfit(why)) => EffectOutcome::Failed(ToolFailure::Unfit(why)),
            Err(Refused::Failed(why)) => EffectOutcome::Failed(ToolFailure::Invalid(why)),
        }
    }

    /// One call of an MCP tool as the persona, its answer read by `read`.
    async fn call_mcp<T>(
        &self,
        permit: Permit,
        request: ToolRequest,
        read: impl FnOnce(McpAnswer) -> T,
    ) -> EffectOutcome<T, ToolFailure> {
        let unavailable =
            |reason: &str| EffectOutcome::Failed(ToolFailure::Unavailable(reason.into()));
        let Some(core) = self.core.upgrade() else {
            return unavailable("Bosco's personas are stopped");
        };
        let mut found = lookup(&core, &request.persona, &request.server, &request.name);
        // A server still starting (just after the host started) is waited for, within the
        // call's own time, before the tool is taken as unreachable.
        if let Lookup::NotAdmitted(persona) = &found
            && let Some(service) = core.service(persona)
        {
            let _ = tokio::time::timeout(request.timeout, service.wait_for_mcp()).await;
            found = lookup(&core, &request.persona, &request.server, &request.name);
        }
        let (persona, admitted) = match found {
            Lookup::Granted(persona, admitted) => (persona, admitted),
            Lookup::NotGranted => {
                return EffectOutcome::Failed(ToolFailure::Refused(
                    "the persona is not granted this exact tool now".into(),
                ));
            }
            Lookup::NotAdmitted(_) => {
                return unavailable("the persona's MCP server does not offer this tool now");
            }
        };
        let host = PersonaHost::from_core(core);
        let cancel = CancellationToken::new();
        let call = host.call_mcp_tool(
            &persona,
            &request.requester,
            GrantedMcpTool {
                server: &request.server,
                tool: &request.name,
                wire: &admitted.wire,
            },
            request.arguments,
            &cancel,
        );
        tokio::pin!(call);
        let outcome = tokio::select! {
            outcome = &mut call => outcome,
            () = tokio::time::sleep(request.timeout) => {
                // Interrupting lets the harness tell the server to drop the request; the
                // outcome stays unknown.
                cancel.cancel();
                call.await
            }
        };
        // The permit was this call's: spent once it is over.
        drop(permit);
        match outcome {
            Ok(DirectOutcome::Answered {
                structured,
                text,
                is_error,
                ..
            }) => EffectOutcome::Succeeded(read(McpAnswer {
                structured,
                text,
                is_error,
            })),
            Ok(DirectOutcome::Rejected(code)) => EffectOutcome::Failed(ToolFailure::Rejected(code)),
            Ok(DirectOutcome::NotSent) => unavailable("the MCP server is not connected"),
            Ok(DirectOutcome::Unknown(_)) => EffectOutcome::InDoubt,
            Err(refusal) => EffectOutcome::Failed(failure(&refusal)),
        }
    }
}

impl PersonaTools for HostTools {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        let core = self.core.upgrade()?;
        if let Some(id) = server.strip_prefix(WORKFLOW_SERVER) {
            return Some(ToolDescription {
                input_schema: Some(core.extensions.opened(id, name)?),
            });
        }
        if server == NATIVE_SERVER {
            native_holder(&core, persona, name)?;
            let mut schema = native_tool(name)?.schema()["parameters"].take();
            // The tools ignore an argument they do not know; a definition must not carry one.
            schema["additionalProperties"] = json!(false);
            return Some(ToolDescription {
                input_schema: Some(schema),
            });
        }
        match lookup(&core, persona, server, name) {
            Lookup::Granted(_, admitted) => Some(ToolDescription {
                input_schema: Some(admitted.input_schema),
            }),
            Lookup::NotGranted | Lookup::NotAdmitted(_) => None,
        }
    }

    fn only_reads(&self, persona: &str, server: &str, name: &str) -> bool {
        let Some(core) = self.core.upgrade() else {
            return false;
        };
        matches!(lookup(&core, persona, server, name), Lookup::Granted(_, tool) if tool.read_only)
    }

    fn unfit(&self, tool: &Value) -> Option<String> {
        self.core.upgrade()?.extensions.unfit(tool)
    }

    fn perform_text(
        &self,
        permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, TextAnswer, ToolFailure> {
        Box::pin(async move {
            let unavailable =
                |reason: &str| EffectOutcome::Failed(ToolFailure::Unavailable(reason.into()));
            if request.server != NATIVE_SERVER {
                return self
                    .call_mcp(permit, request, |answer| {
                        let (text, cut) = answer
                            .text
                            .map_or((None, false), |text| (Some(text.text), text.cut));
                        TextAnswer {
                            text,
                            cut,
                            is_error: answer.is_error,
                        }
                    })
                    .await;
            }
            let Some(core) = self.core.upgrade() else {
                return unavailable("Bosco's personas are stopped");
            };
            let outcome = call_native(&core, &request).await;
            // The permit was this call's: spent once it is over.
            drop(permit);
            match outcome {
                Ok(answer) => EffectOutcome::Succeeded(answer),
                Err(failure) => EffectOutcome::Failed(failure),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::native_answer;
    use crate::personas::{McpGrant, Persona, Roster};
    use serde_json::json;
    use withnav_harness::tools::ToolResult;

    // Given results of the native tools: a whole file, a listing and a search stopped at their own
    //   limit, and a page that sends to another site
    // When a step reads them
    // Then what is missing is said (`cut`), and a page elsewhere is an error, not content
    #[test]
    fn a_native_result_says_what_it_left_out() {
        let read = |metadata| {
            let answer = native_answer(ToolResult::ok("x").with_metadata(metadata)).unwrap();
            (answer.cut, answer.is_error)
        };
        assert_eq!(read(json!(null)), (false, false));
        assert_eq!(read(json!({"truncated": true})), (true, false));
        assert_eq!(read(json!({"truncated": false})), (false, false));
        assert_eq!(read(json!({"partial": "deadline"})), (true, false));
        assert_eq!(read(json!({"partial": null})), (false, false));
        assert_eq!(
            read(json!({"code": "redirect_cross_origin"})),
            (false, true)
        );
    }

    // Given a Shopper definition granting `a_`/`b`, which the owner's editor accepts in place of
    //   `a`/`_b` (both are valid grants and both are the wire name `mcp__a___b`)
    // When a call names each pair, and then the server `a` is granted whole
    // Then only the granted pair is granted, never the other one through the shared wire name;
    //   a whole server still grants every tool of it
    #[test]
    fn a_grant_is_matched_on_its_pair_never_on_its_wire_name_alone() {
        let mut definition = Roster::builtin()
            .definition(Persona::Shopper)
            .unwrap()
            .clone();
        let old = McpGrant {
            server: "a".into(),
            tool: "_b".into(),
        };
        let new = McpGrant {
            server: "a_".into(),
            tool: "b".into(),
        };
        assert_eq!((old.invalid(), new.invalid()), (None, None));
        assert_eq!(old.wire(), new.wire());
        definition.mcp = vec![new];
        definition.mcp_servers = vec![];
        assert!(definition.grants_mcp("a_", "b"));
        assert!(!definition.grants_mcp("a", "_b"));
        definition.mcp_servers = vec!["a".into()];
        assert!(definition.grants_mcp("a", "_b"));
    }
}
