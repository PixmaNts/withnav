//! The rights a definition change asks for: which declared inputs it adds and which it drops.
//!
//! A workflow reads only the inputs it declares (`inputs`), so the difference between the base
//! and the proposed `inputs` is what an approval would grant or take away. The owner's question shows
//! it even when empty, and its exact form is part of the question's binding, so it is always written
//! the same way: two sorted lists of distinct names.
//!
//! A workflow also calls the MCP tools its `tool` steps name, as its persona: an approval grants
//! exactly those calls to that version. Each is one more right in the same lists, written
//! `mcp:<server>/<tool>` ([`tool_right`]): a server id never holds `/` (`[a-z0-9_-]`), so the
//! first `/` after the prefix always ends it, and no declared input is accepted beside it. A
//! client that does not know the form still sees a right asked for. A step that calls one of the
//! host's native tools asks for `native:<name>` the same way.
//!
//! A workflow also reads, without a written rule, the sites its `fetch` tool steps write in plain:
//! each is the same `net:` right as a source's ([`fetched_sites`]).
//!
//! A source holds one right instead: `net:<scheme>://<host>[:<port>]` for the canonical origin of
//! its fixed fetch URL. The origin is lowercased with the default port omitted, so two spellings
//! of one origin are one right, and the approval binds exactly that origin (`rights::NET_RIGHT`).

use super::blocks;
use super::workflow::{Step, StepKind, Tool, Workflow};
use crate::n0::syntax::{self, BinOp, Kind};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use url::Url;

/// What starts the right to call one MCP tool.
pub(crate) const TOOL_RIGHT: &str = "mcp:";

/// What starts the right to call one of the host's native tools: `native:<name>`.
pub const NATIVE_RIGHT: &str = "native:";

/// The server id that stands for the host's native tools where a tool is named by server and name.
/// A definition never holds it (a server id is not empty), so it cannot be an MCP server's.
pub const NATIVE_SERVER: &str = "";

/// What starts the right to fetch one source origin: `net:<scheme>://<host>[:<port>]`.
pub(crate) const NET_RIGHT: &str = "net:";

/// Rights the proposed version holds and the base does not (`added`), and the reverse
/// (`removed`): its declared inputs and the tools it calls. `base` is `None` for a new
/// definition.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RightsDelta {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl RightsDelta {
    /// The JSON the binding hashes and the question shows: `{"added":[..],"removed":[..]}`.
    pub fn to_value(&self) -> Value {
        json!({"added": self.added, "removed": self.removed})
    }
}

/// The right to call `tool` of `server`: `mcp:<server>/<tool>`.
pub(crate) fn tool_right(server: &str, tool: &str) -> String {
    format!("{TOOL_RIGHT}{server}/{tool}")
}

/// The tools the `tool` steps of `steps` call, at any depth.
fn called(steps: &[Step]) -> impl Iterator<Item = &Tool> {
    blocks::all(steps)
        .into_iter()
        .filter_map(|step| match &step.kind {
            StepKind::Tool(tool) => Some(tool),
            // No other kind asks for a right of its own: what an agent or a called workflow
            // may do is held by the persona and by the callee.
            StepKind::If(_)
            | StepKind::Decide(_)
            | StepKind::Loop(_)
            | StepKind::Ask(_)
            | StepKind::Agent(_)
            | StepKind::Transform(_)
            | StepKind::Task(_)
            | StepKind::FindTasks(_)
            | StepKind::Seen(_)
            | StepKind::Output(_)
            | StepKind::Call(_)
            | StepKind::Schedule(_) => None,
        })
}

/// The MCP tools `workflow`'s `tool` steps call, at any depth, as `(server, tool)`.
pub fn tools(workflow: &Workflow) -> BTreeSet<(String, String)> {
    called(&workflow.steps)
        .filter(|tool| tool.server != NATIVE_SERVER)
        .map(|tool| (tool.server.clone(), tool.name.clone()))
        .collect()
}

/// The native tools `workflow`'s `tool` steps call, at any depth.
pub fn native_tools(workflow: &Workflow) -> BTreeSet<String> {
    called(&workflow.steps)
        .filter(|tool| tool.server == NATIVE_SERVER)
        .map(|tool| tool.name.clone())
        .collect()
}

/// For each `fetch` tool step of `steps`, at any depth, the site its `url` writes in plain
/// (`https://host[:port]`); `None` when the site comes from data.
pub fn fetched_sites(steps: &[Step]) -> Vec<Option<String>> {
    called(steps)
        .filter(|tool| tool.server == NATIVE_SERVER && tool.name == "fetch")
        .map(|tool| written_site(tool.arguments.get("url")?))
        .collect()
}

/// The site of a url expression: of a literal, or of the literal a concatenation starts with
/// when what is added after it cannot change its host.
pub(crate) fn written_site(expression: &str) -> Option<String> {
    let parsed = syntax::parse(expression, &syntax::Limits::default()).ok()?;
    let mut first = &parsed;
    let mut followed = false;
    while let Kind::Binary(BinOp::Add, left, _) = &first.kind {
        first = left;
        followed = true;
    }
    let Kind::Str(text) = &first.kind else {
        return None;
    };
    let (_, rest) = text.split_once("://")?;
    if followed && !rest.contains(['/', '?', '#']) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .then(|| url.origin().ascii_serialization())
}

/// Whether `url` is on one of `sites`: the same host with or without `www.`, on the same port,
/// by the site's scheme or its https.
pub fn on_sites(sites: &BTreeSet<String>, url: &Url) -> bool {
    fn host(url: &Url) -> Option<&str> {
        url.host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host))
    }
    sites
        .iter()
        .filter_map(|site| Url::parse(site).ok())
        .any(|site| {
            host(&site) == host(url)
                && site.port() == url.port()
                && (site.scheme() == url.scheme()
                    || (site.scheme() == "http" && url.scheme() == "https"))
        })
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

/// Every right `definition` holds: its inputs, its tool calls and the sites it reads, or for a
/// source the canonical origin of its one fixed fetch URL.
fn rights(definition: &Value) -> BTreeSet<String> {
    if definition["kind"] == super::source::KIND {
        return super::source::fetch_origin(definition)
            .map(|origin| format!("{NET_RIGHT}{origin}"))
            .into_iter()
            .collect();
    }
    let mut rights = inputs(definition);
    let Ok(workflow) = Workflow::read(definition) else {
        return rights;
    };
    rights.extend(
        tools(&workflow)
            .into_iter()
            .map(|(server, tool)| tool_right(&server, &tool)),
    );
    rights.extend(
        native_tools(&workflow)
            .into_iter()
            .map(|name| format!("{NATIVE_RIGHT}{name}")),
    );
    rights.extend(
        fetched_sites(&workflow.steps)
            .into_iter()
            .flatten()
            .map(|site| format!("{NET_RIGHT}{site}")),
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
    use serde_json::json;
    use std::collections::BTreeSet;
    use url::Url;

    /// A whole workflow whose steps call `tools`, each given as its `tool` object.
    fn calling(inputs: &[&str], steps: Value) -> Value {
        let mut definition = crate::definitions::workflow::tests::document(steps);
        definition["inputs"] = json!(inputs);
        definition
    }

    fn mcp(id: &str, server: &str, name: &str) -> Value {
        json!({"id": id, "tool": {"server": server, "name": name, "arguments": {},
            "result": {"r": {"type": "string"}}}})
    }

    fn native(id: &str, name: &str) -> Value {
        json!({"id": id, "tool": {"native": name, "arguments": {},
            "text": {"max_bytes": 1, "too_long": "refuse"}}})
    }

    #[test]
    fn rights_delta_lists_added_and_removed_inputs_and_tools_sorted_once() {
        let new = calling(&["mail", "bank", "mail"], json!([]));
        let empty = delta(None, &calling(&[], json!([])));
        assert!(empty.added.is_empty() && empty.removed.is_empty());
        assert_eq!(empty.to_value(), json!({"added": [], "removed": []}));
        assert_eq!(
            delta(None, &new).to_value(),
            json!({"added": ["bank", "mail"], "removed": []})
        );
        let calls = calling(
            &[],
            json!([mcp("a", "s", "t"), {"id": "b", "if": "True",
                "then": [mcp("c", "s", "t")], "else": [mcp("d", "r", "u")]}]),
        );
        assert_eq!(
            delta(None, &calls).to_value(),
            json!({"added": ["mcp:r/u", "mcp:s/t"], "removed": []})
        );
        assert_eq!(
            delta(Some(&calls), &calling(&[], json!([]))).to_value(),
            json!({"added": [], "removed": ["mcp:r/u", "mcp:s/t"]})
        );
        let base = calling(&["mail", "calendar"], json!([]));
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
        let calls = calling(
            &[],
            json!([native("a", "read"), {"id": "b", "if": "True",
                "then": [native("c", "glob")], "else": [native("d", "read")]},
                mcp("e", "s", "t")]),
        );
        let added = ["mcp:s/t", "native:glob", "native:read"];
        assert_eq!(
            delta(None, &calls).to_value(),
            json!({"added": added, "removed": []})
        );
        assert_eq!(
            delta(Some(&calls), &calling(&[], json!([]))).to_value(),
            json!({"added": [], "removed": added})
        );
        assert_eq!(
            tools(&Workflow::read(&calls).unwrap()),
            BTreeSet::from([("s".into(), "t".into())])
        );
    }

    // Given fetch urls written whole, joined to data after or before the host ends, or all data
    // When their sites are read, then an address is compared with a shown site
    // Then only a host nothing can change is a site; `www.` and https are the same one
    #[test]
    fn a_fetch_shows_only_a_site_written_in_plain() {
        let site = |url: &str| written_site(url);
        for (expression, written) in [
            ("'https://Example.org/a'", "https://example.org"),
            ("'http://example.org:8080'", "http://example.org:8080"),
            (
                "'https://example.org/q=' + item.name + '&n=2'",
                "https://example.org",
            ),
            ("'https://example.org?q=' + item", "https://example.org"),
        ] {
            assert_eq!(site(expression).as_deref(), Some(written), "{expression}");
        }
        for expression in [
            "event.payload.text",
            "'https://' + item",
            "'https://example.org' + item",
            "item + 'https://example.org/'",
            "'https://example.org/' if item else 'https://other.org/'",
            "'ftp://example.org/'",
        ] {
            assert_eq!(site(expression), None, "{expression}");
        }
        let shown = BTreeSet::from(["http://example.org".to_owned()]);
        let on = |url: &str| on_sites(&shown, &Url::parse(url).unwrap());
        for url in [
            "http://example.org/x",
            "https://www.example.org/x",
            "http://www.example.org:80/",
        ] {
            assert!(on(url), "{url}");
        }
        for url in [
            "http://example.org:8080/",
            "http://api.example.org/",
            "http://example.org.evil.test/",
        ] {
            assert!(!on(url), "{url}");
        }
        let secure = BTreeSet::from(["https://example.org".to_owned()]);
        assert!(!on_sites(
            &secure,
            &Url::parse("http://example.org/").unwrap()
        ));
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
