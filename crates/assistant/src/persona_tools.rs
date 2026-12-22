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
use std::sync::{Arc, Weak};

use assistant_core::definitions::{rights::NATIVE_SERVER, validator::STEP_NATIVE_TOOLS};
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
use withnav_harness::permission::store::PermissionStore;
use withnav_harness::provider::ToolCall;
use withnav_harness::session::{AdmittedMcpTool, UnattendedRefusal};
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
        .services
        .get(&persona)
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
fn failure(refusal: &UnattendedRefusal) -> ToolFailure {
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
    use withnav_harness::tools::{fetch, glob, native};
    if !STEP_NATIVE_TOOLS.contains(&name) {
        return None;
    }
    match name {
        "read" => Some(Box::new(native::ReadTool)),
        "grep" => Some(Box::new(native::GrepTool)),
        "glob" => Some(Box::new(glob::GlobTool)),
        "fetch" => Some(Box::new(fetch::FetchTool::new())),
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
    (defined && granted && core.services.contains_key(&persona)).then_some(persona)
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

    /// The permission rules' own decision, as a session of the persona would get it.
    async fn decide(&self, persona: &Persona, root: &Path) -> Result<(), ToolFailure> {
        let call = ToolCall {
            id: format!("unattended:{}", self.request.requester),
            name: self.request.name.clone(),
            args: self.args.clone(),
            args_valid: true,
        };
        let cx = FloorContext {
            workspace: root.to_path_buf(),
            config_dir: Some(self.core.dirs.config_dir.clone()),
            data_dir: Some(self.core.dirs.data_dir.clone()),
            home: std::env::var_os("HOME").map(PathBuf::from),
            ..FloorContext::default()
        };
        let unreadable =
            || ToolFailure::Unavailable("the permission rules could not be read".into());
        let (agent, target) = (persona.id().to_owned(), self.target.clone());
        let data_dir = self.core.dirs.data_dir.clone();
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
                bound: target.as_deref(),
            })
            .ok()?;
            Some((store, lookup, call, cx))
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(unreadable)?;
        let input = Input {
            control: Control::Normal,
            call: &call,
            commands: &[],
            cx: &cx,
            store: Some(&store),
            agent: persona.id(),
            repeats: 1,
            validated: false,
            bound: self.target.as_deref(),
        };
        match decide::decide_with(&input, Ok(lookup), &NoFlows)
            .await
            .verdict
        {
            Verdict::Run {
                approved_by: ApprovedBy::Rule,
            } => Ok(()),
            Verdict::Run { .. } => Err(ToolFailure::Refused("no written rule allows it".into())),
            Verdict::Deny { message, .. } => Err(ToolFailure::Refused(message)),
            Verdict::AskCaptain { reason, .. } => Err(ToolFailure::Refused(format!(
                "it would ask the owner, who is not there: {reason}"
            ))),
        }
    }
}

/// Calls the native tool `request` names once, if every check allows it now.
async fn call_native(core: &HostCore, request: &ToolRequest) -> Result<TextAnswer, ToolFailure> {
    let refused = |reason: &str| ToolFailure::Refused(reason.into());
    let tool = native_tool(&request.name)
        .ok_or_else(|| refused("a workflow step calls no such native tool"))?;
    let persona = native_holder(core, &request.persona, &request.name)
        .ok_or_else(|| refused("the persona does not hold this native tool now"))?;
    let (Some(root), Some(files)) = (core.roots.get(&persona), core.files.get(&persona).cloned())
    else {
        return Err(refused("the persona has no working folder"));
    };
    let mut args = Value::Object(request.arguments.clone());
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
        args: args.clone(),
        target,
    };
    let persona = call.gate(GatePoint::Admission)?;
    call.decide(&persona, root).await?;
    // Read again right before the call: a grant withdrawn during the decision stops it.
    call.gate(GatePoint::Dispatch)?;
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
        Ok(Ok(result)) => Ok(native_answer(result)),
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
        Err(_) => Err(ToolFailure::Unavailable(
            "the native tool did not finish in time".into(),
        )),
    }
}

/// The most bytes of a page `fetch` converts to text.
const FETCH_CONVERTED_BYTES: u64 = 2 * 1024 * 1024;

/// A native result as a step reads it. A picture, or a page that sends to another site, comes with
/// a sentence for a model instead of the content asked for: a step would take it for the content,
/// so it counts as an error. A search or listing stopped at its own limit is `cut`; an output cut
/// at the tool's size is longer than any text a step may declare. `fetch` converts only the first
/// [`FETCH_CONVERTED_BYTES`] of a page and says so in its text alone, which is `cut` as well.
fn native_answer(result: ToolResult) -> TextAnswer {
    let page_cut = result.metadata["format"] != "html"
        && result.metadata["body_bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > FETCH_CONVERTED_BYTES);
    let partial = result.metadata["truncated"] == true || !result.metadata["partial"].is_null();
    TextAnswer {
        is_error: result.status != ToolStatus::Ok
            || !result.images.is_empty()
            || result.metadata["code"] == "redirect_cross_origin",
        cut: partial || page_cut,
        text: Some(result.output),
    }
}

impl Actuator for HostTools {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, request: &ToolRequest) -> EffectClass {
        if request.server == NATIVE_SERVER {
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
            return unavailable("the assistant's personas are stopped");
        };
        let mut found = lookup(&core, &request.persona, &request.server, &request.name);
        // A server still starting (just after the host started) is waited for, within the
        // call's own time, before the tool is taken as unreachable.
        if let Lookup::NotAdmitted(persona) = &found
            && let Some(service) = core.services.get(persona)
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
                return unavailable("the assistant's personas are stopped");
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
    //   limit, a page longer than what is converted, the same page asked raw, and one that sends to
    //   another site
    // When a step reads them
    // Then what is missing is said (`cut`), and a page elsewhere is an error, not content
    #[test]
    fn a_native_result_says_what_it_left_out() {
        let read = |metadata| {
            let answer = native_answer(ToolResult::ok("x").with_metadata(metadata));
            (answer.cut, answer.is_error)
        };
        assert_eq!(read(json!(null)), (false, false));
        assert_eq!(read(json!({"truncated": true})), (true, false));
        assert_eq!(read(json!({"truncated": false})), (false, false));
        assert_eq!(read(json!({"partial": "deadline"})), (true, false));
        assert_eq!(read(json!({"partial": null})), (false, false));
        let page = |format| json!({"format": format, "body_bytes": 3 * 1024 * 1024});
        assert_eq!(read(page("markdown")), (true, false));
        assert_eq!(read(page("html")), (false, false));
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
