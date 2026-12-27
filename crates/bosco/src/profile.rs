//! The assistant's session composition: its own contract and persona, no tool, no workspace
//! instruction file, and a flow catalogue without the editor.
//!
//! A tool reaches a session only through the ceiling ([`ToolCeiling`]), which the harness
//! enforces both when it advertises tools to the model and when it dispatches a call, in fresh,
//! resumed and child sessions alike. This first profile allows none: a code tool the model asks
//! for is refused, and the assistant can only answer in text.

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use withnav_harness::agent::definitions::{
    AgentAccess, AgentDefinition, AgentId, AgentMode, AgentSource, Agents,
};
use withnav_harness::agent::host::{HostComposition, ToolCeiling, ToolGate};
use withnav_harness::flows::profile::FlowProfile;

/// Triggers raised by an editor, which the assistant has none of.
const EDITOR_TRIGGERS: [&str; 4] = ["conversation", "diagnostics", "idle", "save"];

/// The one primary agent sessions run as.
pub const AGENT: &str = "assistant";

/// The first system message of every request.
pub const CONTRACT: &str = "You are Bosco, the owner's personal assistant. You keep track of their \
recurring follow-up (mail, bills, reminders) and propose what to do next; the owner decides. \
You have no tool in this version: answer in text, say plainly what you do not know, and never \
claim to have done something you could not do.";

/// What the model writing a compaction summary is told it is doing.
pub const SUMMARY_PROMPT: &str = "You write the memory of a conversation between the owner and \
their personal assistant: what the owner asked, what was decided, what is still pending and by \
when. Keep names, amounts and dates exact.";

const PERSONA: &str = "Answer briefly. When a request needs information you were not given, \
ask one question.";

/// The assistant's composition: no tool, and a gate that refuses every action.
pub fn composition() -> Arc<HostComposition> {
    compose(
        CONTRACT,
        ToolCeiling::Only(BTreeSet::new()),
        Agents::from_definitions([AgentDefinition {
            id: AgentId::parse(AGENT).expect("a valid agent id"),
            description: "The owner's personal assistant".into(),
            mode: AgentMode::Primary,
            prompt: PERSONA.into(),
            model: None,
            tools: Default::default(),
            access: AgentAccess::Full,
            source: AgentSource::Builtin,
            extra: Default::default(),
        }]),
        crate::grants::GrantGate::tool_less(),
    )
}

/// The one way the assistant builds a composition: no workspace instruction file, the
/// assistant's flows and summary instructions, and a tool gate, which is required: no
/// assistant session runs without its policy consulted before each action.
pub(crate) fn compose(
    contract: &str,
    tools: ToolCeiling,
    agents: Agents,
    gate: Arc<dyn ToolGate>,
) -> Arc<HostComposition> {
    Arc::new(HostComposition {
        contract: Arc::from(contract),
        tools,
        agents: Some(Arc::new(agents)),
        local_instructions: false,
        flows: flows(),
        summary_prompt: Arc::from(SUMMARY_PROMPT),
        tool_change_note: true,
        only_model: None,
        gate: Some(gate),
        keeps_questions: true,
    })
}

/// The shared flow catalogue without its editor triggers, its editor and intent inputs and the
/// editor remark action. Its only built-ins are the permission flows; no workspace file is read
/// into a flow and no legacy pipeline is converted.
pub fn flows() -> Arc<FlowProfile> {
    static PROFILE: LazyLock<Arc<FlowProfile>> = LazyLock::new(|| {
        let mut catalogue = withnav_harness::flows::catalogue::catalogue();
        catalogue
            .triggers
            .retain(|t| !EDITOR_TRIGGERS.contains(&t.name.as_str()));
        catalogue
            .inputs
            .retain(|i| !matches!(i.source.as_str(), "editor" | "intent"));
        for input in &mut catalogue.inputs {
            input
                .triggers
                .retain(|t| !EDITOR_TRIGGERS.contains(&t.as_str()));
        }
        catalogue.actions.retain(|a| a.name != "remark");
        for action in &mut catalogue.actions {
            action
                .allowed_triggers
                .retain(|t| !EDITOR_TRIGGERS.contains(&t.as_str()));
        }
        catalogue.validate().expect("valid flow catalogue");
        Arc::new(FlowProfile {
            catalogue,
            builtins: withnav_harness::flows::builtin::permission_definitions,
            files: Arc::from([]),
            legacy_pipeline: false,
        })
    });
    Arc::clone(&PROFILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_has_no_tool_no_editor_and_no_workspace_file() {
        let host = composition();
        for tool in [
            "read",
            "write",
            "edit",
            "bash",
            "grep",
            "glob",
            "fetch",
            "skill",
            "task",
            "ask",
            "mcp__x__y",
        ] {
            assert!(!host.permits(tool), "{tool}");
        }
        assert!(!host.local_instructions);
        assert!(host.gate.is_some());
        assert_eq!(&*host.contract, CONTRACT);
        let agents = host.agents.as_ref().expect("an explicit roster");
        assert!(agents.get(AGENT).is_some());
        let flows = &host.flows;
        assert!(flows.files.is_empty());
        assert!(!flows.legacy_pipeline);
        for trigger in &flows.catalogue.triggers {
            assert!(
                !EDITOR_TRIGGERS.contains(&trigger.name.as_str()),
                "{}",
                trigger.name
            );
        }
        assert!(
            flows
                .catalogue
                .inputs
                .iter()
                .all(|i| !matches!(i.source.as_str(), "editor" | "intent"))
        );
        let builtins: Vec<String> = (flows.builtins)()
            .into_iter()
            .map(|(d, _)| d.flow.name)
            .collect();
        let editor: Vec<String> = withnav_harness::flows::builtin::all_definitions()
            .into_iter()
            .map(|(d, _)| d.flow.name)
            .filter(|name| !builtins.contains(name))
            .collect();
        assert!(!editor.is_empty(), "WithNav's editor flows stay out");
        assert!(
            builtins.iter().all(|name| !name.starts_with("navigator")),
            "{builtins:?}"
        );
        assert!(builtins.iter().any(|name| name == "permission-default"));
        for (definition, templates) in (flows.builtins)() {
            definition
                .validate(
                    &flows.catalogue,
                    &instinct_flow::Capabilities { images: false },
                    &templates,
                )
                .unwrap();
        }
    }
}
