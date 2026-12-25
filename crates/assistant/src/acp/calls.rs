//! The unfinished tool calls of a turn. A permission request names one and may carry nothing but
//! its id (the content came in an earlier `tool_call`), so what was shown of each is kept here.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// Unfinished calls kept at once.
const MAX_CALLS: usize = 32;
/// Serialized bytes kept of one call, and of its id.
/// A source file sent both as input and as a diff is kept whole; all calls stay within 16 MiB.
const MAX_CALL_BYTES: usize = 512 * 1024;
const MAX_ID_BYTES: usize = 200;
/// The fields of an update that are kept.
const KEPT: [&str; 5] = ["title", "kind", "rawInput", "content", "locations"];

#[derive(Default, Clone)]
struct Call {
    fields: Map<String, Value>,
    /// The fields too big to keep, until a later value of theirs fits.
    cut: BTreeSet<String>,
    /// First seen through an update while calls were being left out: its start may be lost.
    partial: bool,
}

impl Call {
    fn set(&mut self, key: &str, value: &Value) {
        if value.is_null() {
            return;
        }
        self.fields.remove(key);
        self.cut.remove(key);
        let size = |value: &Value| value.to_string().len();
        let held: usize = self.fields.values().map(size).sum();
        if held + size(value) > MAX_CALL_BYTES {
            self.cut.insert(key.into());
        } else {
            self.fields.insert(key.into(), value.clone());
        }
    }
}

fn says_something(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    }
}

#[derive(Default)]
pub(super) struct Calls {
    open: Vec<(String, Call)>,
    /// A call was left out for lack of room: an unknown one may be only partly shown.
    full: bool,
}

impl Calls {
    fn position(&self, id: &Value) -> Option<usize> {
        let id = id.as_str()?;
        self.open.iter().position(|(held, _)| held == id)
    }

    /// Takes a `tool_call` or `tool_call_update`.
    pub fn update(&mut self, update: &Value) {
        let index = self.position(&update["toolCallId"]);
        if matches!(update["status"].as_str(), Some("completed" | "failed")) {
            if let Some(index) = index {
                self.open.swap_remove(index);
            }
            return;
        }
        let index = match (index, update["toolCallId"].as_str()) {
            (Some(index), _) => index,
            (None, Some(id)) if self.open.len() < MAX_CALLS && id.len() <= MAX_ID_BYTES => {
                let partial = self.full && update["sessionUpdate"] != "tool_call";
                let call = Call {
                    partial,
                    ..Call::default()
                };
                self.open.push((id.into(), call));
                self.open.len() - 1
            }
            _ => {
                self.full = true;
                return;
            }
        };
        for key in KEPT {
            self.open[index].1.set(key, &update[key]);
        }
    }

    /// The call of a permission request laid over what is held of it, and whether that falls
    /// short of the whole call.
    pub fn whole(&self, request: &Value) -> (Value, bool) {
        let held = self.position(&request["toolCallId"]);
        let mut call = held.map_or_else(Call::default, |index| self.open[index].1.clone());
        for (key, value) in request.as_object().into_iter().flatten() {
            call.set(key, value);
        }
        // A kind says what sort of call it is, nothing of what it does; nor does an empty value.
        let shown = KEPT
            .iter()
            .any(|key| *key != "kind" && call.fields.get(*key).is_some_and(says_something));
        let lost = call.partial || (held.is_none() && self.full);
        let incomplete = !call.cut.is_empty() || !shown || lost;
        (Value::Object(call.fields), incomplete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn incomplete(calls: &Calls, id: &str) -> bool {
        calls.whole(&json!({"toolCallId": id})).1
    }

    fn update(event: &str, id: &str, key: &str, value: Value) -> Value {
        let mut update = json!({"sessionUpdate": event, "toolCallId": id});
        update[key] = value;
        update
    }

    #[test]
    fn a_kind_alone_shows_nothing_of_a_call() {
        let request = json!({"toolCallId": "c", "kind": "execute", "status": "pending"});
        assert!(Calls::default().whole(&request).1);
        let empty = json!({"toolCallId": "c", "kind": "edit", "title": " ", "content": [],
            "locations": [], "rawInput": {}});
        assert!(Calls::default().whole(&empty).1);
    }

    #[test]
    fn a_call_left_out_for_lack_of_room_stays_partial_when_it_comes_back() {
        let mut calls = Calls::default();
        for i in 0..=MAX_CALLS {
            calls.update(&update("tool_call", &i.to_string(), "title", json!("t")));
        }
        let dropped = MAX_CALLS.to_string();
        calls.update(&json!({"toolCallId": "0", "status": "completed"}));
        calls.update(&update("tool_call_update", &dropped, "title", json!("t")));
        assert!(incomplete(&calls, &dropped));
        // One announced once there is room is whole.
        calls.update(&json!({"toolCallId": "1", "status": "completed"}));
        calls.update(&update("tool_call", "new", "title", json!("t")));
        assert!(!incomplete(&calls, "new"));
    }

    #[test]
    fn a_source_file_is_shown_whole_and_a_replaced_field_heals_the_call() {
        let mut calls = Calls::default();
        let file = "x".repeat(200 * 1024);
        calls.update(&update(
            "tool_call",
            "c",
            "rawInput",
            json!({"content": file}),
        ));
        calls.update(&update(
            "tool_call_update",
            "c",
            "content",
            json!([{"new": file}]),
        ));
        assert!(!incomplete(&calls, "c"));
        let huge = "x".repeat(MAX_CALL_BYTES);
        calls.update(&update("tool_call_update", "c", "content", json!(huge)));
        assert!(incomplete(&calls, "c"));
        calls.update(&update("tool_call_update", "c", "content", json!("small")));
        assert!(!incomplete(&calls, "c"));
    }
}
