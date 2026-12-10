//! What a host product composes its sessions from: the contract every turn request starts with,
//! the ceiling on the tools a session may hold, the agent roster, whether the workspace's local
//! instructions are read, the flow profile its sessions' flows run with, and the instructions of
//! the compaction summary request.
//!
//! WithNav's composition ([`HostComposition::withnav`]) keeps every existing choice: the coding
//! contract, no tool ceiling, agents discovered from the built-ins and the agent folders,
//! `AGENTS.md`/`CLAUDE.md`/`rules.md` discovery, WithNav's flow catalogue, built-ins and intent
//! input, and the coding agent's summary instructions. Another host on the same turn loop passes its
//! own. The ceiling is enforced where a tool is advertised and where it is dispatched
//! ([`crate::agent::actor::AgentActor::tool_allowed_for_role`]), so a tool that reaches the
//! registry later (an MCP refresh, a hook, the skills snapshot) is still neither offered to the
//! model nor run.

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use super::compaction::SUMMARY_PROMPT;
use super::definitions::Agents;
use super::prompt::SYSTEM_CONTRACT;
use crate::flows::profile::FlowProfile;

/// Which registry tools a host's sessions may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCeiling {
    /// Every tool the session assembles: WithNav's behaviour.
    Unbounded,
    /// Only these names; any other tool is absent from requests and refused at dispatch.
    Only(BTreeSet<String>),
    /// [`Self::Only`]'s names, plus every tool of these MCP server ids (wire names
    /// `mcp__<id>__…`): for servers the host starts without knowing their tools in advance.
    /// Server ids never contain `__`, so one id's prefix never covers another id's tools.
    OnlyWithServers {
        names: BTreeSet<String>,
        mcp_servers: BTreeSet<String>,
    },
}

impl ToolCeiling {
    pub fn only<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Only(names.into_iter().map(Into::into).collect())
    }

    pub fn permits(&self, name: &str) -> bool {
        match self {
            Self::Unbounded => true,
            Self::Only(names) => names.contains(name),
            Self::OnlyWithServers { names, mcp_servers } => {
                names.contains(name)
                    || name
                        .strip_prefix("mcp__")
                        .and_then(|rest| rest.split_once("__"))
                        .is_some_and(|(server, tool)| {
                            !tool.is_empty() && mcp_servers.contains(server)
                        })
            }
        }
    }
}

/// A host's session composition. Cheap to share behind an `Arc`.
#[derive(Debug, Clone)]
pub struct HostComposition {
    /// The first system message of every turn request.
    pub contract: Arc<str>,
    pub tools: ToolCeiling,
    /// The agents a session may run as. `None` discovers them (built-ins, then the OpenCode,
    /// user and project agent folders); `Some` is the whole roster, nothing is read from disk.
    pub agents: Option<Arc<Agents>>,
    /// Whether the workspace's local instruction files join the request.
    pub local_instructions: bool,
    /// The catalogue, built-ins and workspace inputs of the sessions' flows.
    pub flows: Arc<FlowProfile>,
    /// What the model writing a compaction summary is told it is doing.
    pub summary_prompt: Arc<str>,
}

static WITHNAV: LazyLock<Arc<HostComposition>> = LazyLock::new(|| {
    Arc::new(HostComposition {
        contract: Arc::from(SYSTEM_CONTRACT),
        tools: ToolCeiling::Unbounded,
        agents: None,
        local_instructions: true,
        flows: FlowProfile::withnav(),
        summary_prompt: Arc::from(SUMMARY_PROMPT),
    })
});

impl HostComposition {
    /// WithNav's composition, shared.
    pub fn withnav() -> Arc<Self> {
        Arc::clone(&WITHNAV)
    }

    pub fn permits(&self, tool: &str) -> bool {
        self.tools.permits(tool)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withnav_keeps_the_coding_contract_and_every_tool() {
        let host = HostComposition::withnav();
        assert_eq!(&*host.contract, SYSTEM_CONTRACT);
        assert_eq!(host.tools, ToolCeiling::Unbounded);
        assert!(host.agents.is_none());
        assert!(host.local_instructions);
        assert!(Arc::ptr_eq(&host.flows, &FlowProfile::withnav()));
        assert_eq!(&*host.summary_prompt, SUMMARY_PROMPT);
        for tool in ["read", "write", "edit", "bash", "mcp__x__y", "anything"] {
            assert!(host.permits(tool));
        }
    }

    #[test]
    fn an_explicit_ceiling_permits_only_its_names() {
        let ceiling = ToolCeiling::only(["ask"]);
        assert!(ceiling.permits("ask"));
        for tool in [
            "read", "write", "edit", "bash", "grep", "glob", "fetch", "skill", "task",
        ] {
            assert!(!ceiling.permits(tool), "{tool}");
        }
    }

    #[test]
    fn a_server_ceiling_permits_its_names_and_only_the_named_servers_tools() {
        let ceiling = ToolCeiling::OnlyWithServers {
            names: ["ask".to_owned(), "mcp__poc__state".to_owned()].into(),
            mcp_servers: ["files".to_owned()].into(),
        };
        for tool in [
            "ask",
            "mcp__poc__state",
            "mcp__files__read",
            "mcp__files__a__b",
        ] {
            assert!(ceiling.permits(tool), "{tool}");
        }
        for tool in [
            "read",
            "mcp__poc__mail_read",
            "mcp__files__",
            "mcp__files_x__read",
            "mcp__file__read",
            "files__read",
            "mcp__other__read",
        ] {
            assert!(!ceiling.permits(tool), "{tool}");
        }
    }
}
