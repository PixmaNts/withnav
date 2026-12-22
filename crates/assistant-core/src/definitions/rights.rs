//! The rights a definition change asks for: which declared inputs it adds and which it drops.
//!
//! A workflow reads only the inputs it declares (`inputs`), so the difference between the base
//! and the proposed `inputs` is what an approval would grant or take away. The owner's card shows
//! it even when empty, and its exact form is part of the card's binding, so it is always written
//! the same way: two sorted lists of distinct names.
//!
//! A workflow also calls the MCP tools its `tool` steps name, as its persona: an approval grants
//! exactly those calls to that version. Each is one more right in the same lists, written
//! `mcp:<server>/<tool>` ([`tool_right`]): a server id never holds `/` (`[a-z0-9_-]`), so the
//! first `/` after the prefix always ends it, and no declared input is accepted beside it. A
//! client that does not know the form still sees a right asked for. A step that calls one of the
//! host's native tools asks for `native:<name>` the same way.
//!
//! A source holds one right instead: `net:<scheme>://<host>[:<port>]` for the canonical origin of
//! its fixed fetch URL. The origin is lowercased with the default port omitted, so two spellings
//! of one origin are one right, and the approval binds exactly that origin (`rights::NET_RIGHT`).

use serde_json::{Value, json};
use std::collections::BTreeSet;

/// What starts the right to call one MCP tool.
pub const TOOL_RIGHT: &str = "mcp:";

/// What starts the right to call one of the host's native tools: `native:<name>`.
pub const NATIVE_RIGHT: &str = "native:";

/// The server id that stands for the host's native tools where a tool is named by server and name.
/// A definition never holds it (a server id is not empty), so it cannot be an MCP server's.
pub const NATIVE_SERVER: &str = "";

/// What starts the right to fetch one source origin: `net:<scheme>://<host>[:<port>]`.
pub const NET_RIGHT: &str = "net:";

/// Rights the proposed version holds and the base does not (`added`), and the reverse
/// (`removed`): its declared inputs and the tools it calls. `base` is `None` for a new
/// definition.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RightsDelta {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl RightsDelta {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }

    /// The JSON the binding hashes and the card shows: `{"added":[..],"removed":[..]}`.
    pub fn to_value(&self) -> Value {
        json!({"added": self.added, "removed": self.removed})
    }
}

/// The right to call `tool` of `server`: `mcp:<server>/<tool>`.
pub fn tool_right(server: &str, tool: &str) -> String {
    format!("{TOOL_RIGHT}{server}/{tool}")
}

/// The MCP tools `definition`'s `tool` steps call, at any depth, as `(server, tool)`.
pub fn tools(definition: &Value) -> BTreeSet<(String, String)> {
    super::blocks::all(&definition["steps"])
        .into_iter()
        .filter_map(|step| {
            let tool = step.get("tool")?;
            Some((
                tool["server"].as_str()?.to_owned(),
                tool["name"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// The native tools `definition`'s `tool` steps call, at any depth.
pub fn native_tools(definition: &Value) -> BTreeSet<String> {
    super::blocks::all(&definition["steps"])
        .into_iter()
        .filter_map(|step| Some(step.pointer("/tool/native")?.as_str()?.to_owned()))
        .collect()
}

/// The inputs `definition` declares.
pub fn inputs(definition: &Value) -> BTreeSet<String> {
    definition["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Every right `definition` holds: its inputs and its tool calls, or for a source the canonical
/// origin of its one fixed fetch URL.
fn rights(definition: &Value) -> BTreeSet<String> {
    if definition["kind"] == super::source::KIND {
        return super::source::fetch_origin(definition)
            .map(|origin| format!("{NET_RIGHT}{origin}"))
            .into_iter()
            .collect();
    }
    let mut rights = inputs(definition);
    rights.extend(
        tools(definition)
            .into_iter()
            .map(|(server, tool)| tool_right(&server, &tool)),
    );
    rights.extend(
        native_tools(definition)
            .into_iter()
            .map(|name| format!("{NATIVE_RIGHT}{name}")),
    );
    rights
}

/// The rights delta from `base` (none for a new definition) to `proposed`.
pub fn delta(base: Option<&Value>, proposed: &Value) -> RightsDelta {
    let before = base.map(rights).unwrap_or_default();
    let after = rights(proposed);
    RightsDelta {
        added: after.difference(&before).cloned().collect(),
        removed: before.difference(&after).cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_delta_lists_added_and_removed_inputs_sorted_once() {
        let new = json!({"inputs": ["mail", "bank", "mail"]});
        let empty = delta(None, &json!({"inputs": []}));
        assert!(empty.is_empty());
        assert_eq!(empty.to_value(), json!({"added": [], "removed": []}));
        assert_eq!(
            delta(None, &new).to_value(),
            json!({"added": ["bank", "mail"], "removed": []})
        );
        let calls = json!({"inputs": [], "steps": [
            {"id": "a", "tool": {"server": "s", "name": "t"}},
            {"id": "b", "if": "True", "then": [{"id": "c", "tool": {"server": "s", "name": "t"}}],
             "else": [{"id": "d", "tool": {"server": "r", "name": "u"}}]}
        ]});
        assert_eq!(
            delta(None, &calls).to_value(),
            json!({"added": ["mcp:r/u", "mcp:s/t"], "removed": []})
        );
        assert_eq!(
            delta(Some(&calls), &json!({"inputs": []})).to_value(),
            json!({"added": [], "removed": ["mcp:r/u", "mcp:s/t"]})
        );
        let base = json!({"inputs": ["mail", "calendar"]});
        assert_eq!(
            delta(Some(&base), &new).to_value(),
            json!({"added": ["bank"], "removed": ["calendar"]})
        );
    }

    // Given a workflow whose steps call an MCP tool and native tools, one of them twice and one
    //   inside a branch
    // When its rights are compared with no base, then dropped by the next version
    // Then each native tool is one `native:<name>` right beside the MCP ones, and the MCP list
    //   names no native tool
    #[test]
    fn a_native_tool_is_its_own_right() {
        let calls = json!({"inputs": [], "steps": [
            {"id": "a", "tool": {"native": "read"}},
            {"id": "b", "if": "True", "then": [{"id": "c", "tool": {"native": "glob"}}],
             "else": [{"id": "d", "tool": {"native": "read"}}]},
            {"id": "e", "tool": {"server": "s", "name": "t"}}
        ]});
        assert_eq!(
            delta(None, &calls).to_value(),
            json!({"added": ["mcp:s/t", "native:glob", "native:read"], "removed": []})
        );
        assert_eq!(
            delta(Some(&calls), &json!({"inputs": []})).to_value(),
            json!({"added": [], "removed": ["mcp:s/t", "native:glob", "native:read"]})
        );
        assert_eq!(tools(&calls), BTreeSet::from([("s".into(), "t".into())]));
    }

    #[test]
    fn source_rights_name_the_canonical_origin() {
        let source = |url: &str| json!({"kind": "source", "fetch": {"url": url}});
        assert_eq!(
            delta(None, &source("https://example.org/feed.json")).to_value(),
            json!({"added": ["net:https://example.org"], "removed": []})
        );
        assert_eq!(
            delta(None, &source("https://example.org:8443/feed.json")).to_value(),
            json!({"added": ["net:https://example.org:8443"], "removed": []})
        );
        assert_eq!(
            delta(None, &source("https://Example.ORG:443/feed.json")).to_value(),
            json!({"added": ["net:https://example.org"], "removed": []})
        );
        let base = source("https://example.org/feed.json");
        let moved = source("https://Example.org:8443/feed.json");
        assert_eq!(
            delta(Some(&base), &moved).to_value(),
            json!({
                "added": ["net:https://example.org:8443"],
                "removed": ["net:https://example.org"]
            })
        );
    }
}
