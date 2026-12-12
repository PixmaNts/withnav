//! The rights a definition change asks for: which declared inputs it adds and which it drops.
//!
//! A workflow reads only the inputs it declares (`inputs`), so the difference between the base
//! and the proposed `inputs` is what an approval would grant or take away. The owner's card shows
//! it even when empty, and its exact form is part of the card's binding, so it is always written
//! the same way: two sorted lists of distinct names.
//!
//! A workflow also calls the MCP tools its `tool` steps name (`<server>/<tool>`), as its
//! persona: an approval grants exactly those calls to that version. They are listed under
//! `tools` only when there are any, so the binding of a workflow without a tool step is the one
//! it always had.

use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Inputs the proposed version reads and the base does not (`added`), and the reverse
/// (`removed`). `base` is `None` for a new definition.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RightsDelta {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// The MCP tools the proposed version calls, as `<server>/<tool>`, sorted once.
    pub tools: Vec<String>,
}

impl RightsDelta {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.tools.is_empty()
    }

    /// The JSON the binding hashes and the card shows: `{"added":[..],"removed":[..]}`, with
    /// `"tools":[..]` when the version calls any.
    pub fn to_value(&self) -> Value {
        let mut value = json!({"added": self.added, "removed": self.removed});
        if !self.tools.is_empty() {
            value["tools"] = json!(self.tools);
        }
        value
    }
}

/// The MCP tools `definition`'s `tool` steps call, at any depth, as `<server>/<tool>`.
pub fn tools(definition: &Value) -> BTreeSet<String> {
    super::blocks::all(&definition["steps"])
        .into_iter()
        .filter_map(|step| {
            let tool = step.get("tool")?;
            Some(format!(
                "{}/{}",
                tool["server"].as_str()?,
                tool["name"].as_str()?
            ))
        })
        .collect()
}

fn inputs(definition: &Value) -> BTreeSet<String> {
    definition["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The rights delta from `base` (none for a new definition) to `proposed`.
pub fn delta(base: Option<&Value>, proposed: &Value) -> RightsDelta {
    let before = base.map(inputs).unwrap_or_default();
    let after = inputs(proposed);
    RightsDelta {
        added: after.difference(&before).cloned().collect(),
        removed: before.difference(&after).cloned().collect(),
        tools: tools(proposed).into_iter().collect(),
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
            json!({"added": [], "removed": [], "tools": ["r/u", "s/t"]})
        );
        let base = json!({"inputs": ["mail", "calendar"]});
        assert_eq!(
            delta(Some(&base), &new).to_value(),
            json!({"added": ["bank"], "removed": ["calendar"]})
        );
    }
}
